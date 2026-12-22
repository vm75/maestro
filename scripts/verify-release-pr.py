#!/usr/bin/env python3
"""Fail closed unless the release commit matches a successful, merged PR."""
import json
import os
import subprocess
import sys
import time
from urllib.parse import urlencode


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def api(path, *, paginate=False):
    args = ["gh", "api", "--method", "GET", path]
    if paginate:
        args += ["--paginate", "--slurp"]
    data = json.loads(subprocess.check_output(args, text=True))
    return data


def items(path, key=None):
    pages = api(path, paginate=True)
    return [item for page in pages for item in (page[key] if key else page)]


def qualifying_pr(pr, sha, base):
    return (
        pr.get("state") == "closed"
        and bool(pr.get("merged_at"))
        and pr.get("merge_commit_sha") == sha
        and pr.get("base", {}).get("ref") == "main"
        and pr.get("base", {}).get("sha") == base
    )


def qualifying_run(run, pr, base):
    head = pr["head"]["sha"]
    if (
        run.get("event") != "pull_request"
        or run.get("path", "").split("@", 1)[0] != ".github/workflows/ci.yml"
        or run.get("head_sha") != head
        or run.get("status") != "completed"
        or run.get("conclusion") != "success"
    ):
        return False
    return any(
        association.get("number") == pr["number"]
        and association.get("head", {}).get("sha") == head
        and association.get("base", {}).get("ref") == "main"
        and association.get("base", {}).get("sha") == base
        for association in run.get("pull_requests", [])
    )


def has_required_gate(jobs):
    gates = [job for job in jobs if job.get("name") == "PR validation"]
    return len(gates) == 1 and gates[0].get("status") == "completed" and gates[0].get("conclusion") == "success"


def verify(repo, sha, base, tree):
    prefix = f"repos/{repo}"
    prs = items(f"{prefix}/commits/{sha}/pulls")
    for pr in prs:
        if not qualifying_pr(pr, sha, base):
            continue
        head = pr["head"]["sha"]
        # GitHub retains the pull head ref after branch deletion. Verify the
        # exact source commit and that the tested base was its ancestor.
        git("fetch", "--no-tags", "origin", f"refs/pull/{pr['number']}/head")
        if git("rev-parse", "FETCH_HEAD") != head:
            continue
        if git("merge-base", base, head) != base:
            continue
        if git("rev-parse", f"{head}^{{tree}}") != tree:
            continue
        query = urlencode({"event": "pull_request", "head_sha": head, "per_page": 100})
        runs = items(f"{prefix}/actions/workflows/ci.yml/runs?{query}", "workflow_runs")
        for run in runs:
            if not qualifying_run(run, pr, base):
                continue
            jobs = items(f"{prefix}/actions/runs/{run['id']}/jobs?filter=latest&per_page=100", "jobs")
            if has_required_gate(jobs):
                print(f"Verified release {sha}: PR #{pr['number']}, CI run {run['id']}")
                return True
    return False


def main():
    repo = os.environ["GITHUB_REPOSITORY"]
    sha = git("rev-parse", "HEAD")
    expected = os.environ.get("EXPECTED_SHA")
    if expected and expected != sha:
        raise ValueError("Release checkout does not match expected commit")
    base = git("rev-parse", "HEAD^1")
    tree = git("rev-parse", "HEAD^{tree}")
    # GitHub can finish updating a successful PR run just after the merge.
    # Retry only missing proof, not API failures, and never bypass validation.
    for attempt in range(5):
        if verify(repo, sha, base, tree):
            return
        if attempt < 4:
            time.sleep(5)
    raise ValueError(
        "No successful PR validation for this exact merged tree and base. "
        "Use an up-to-date, successfully validated PR and squash merge."
    )


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
