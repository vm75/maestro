import copy
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch


def load(name):
    path = Path(__file__).resolve().parents[1] / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


version = load("check-release-version")
gate = load("verify-release-pr")


class VersionProgressionTests(unittest.TestCase):
    def test_unchanged_version_and_new_patch(self):
        version.validate("0.14.1", "0.14.1", ["v0.14.1"])
        version.validate("0.14.2", "0.14.1", ["v0.14.1"])

    def test_downgrades_collisions_and_invalid_versions(self):
        for current, previous, tags in [
            ("0.14.0", "0.14.1", []),
            ("0.14.2", "0.14.1", ["v0.14.2"]),
            ("0.14.2", "0.14.1", ["v0.15.0"]),
            ("0.14.01", "0.14.0", []),
            ("0.15.0-rc.01", "0.14.1", []),
            ("0.14.1+build", "0.14.1", []),
        ]:
            with self.subTest(current=current, previous=previous, tags=tags):
                with self.assertRaises(ValueError):
                    version.validate(current, previous, tags)

    def test_semver_prerelease_order(self):
        version.validate("0.15.0-rc.10", "0.15.0-rc.2", ["v0.14.1"])
        version.validate("0.15.0", "0.15.0-rc.10", ["v0.15.0-rc.10"])
        with self.assertRaises(ValueError):
            version.validate("0.15.0-rc.2", "0.15.0-rc.10", [])
        with self.assertRaises(ValueError):
            version.validate("0.15.0-rc.1", "0.15.0", [])


class ReleasePRTests(unittest.TestCase):
    def setUp(self):
        self.pr = {
            "number": 19, "state": "closed", "merged_at": "2026-12-22T14:00:00Z",
            "merge_commit_sha": "merged",
            "head": {"sha": "head"},
            "base": {"ref": "main", "sha": "base"},
        }
        self.run = {
            "id": 123, "event": "pull_request", "path": ".github/workflows/ci.yml",
            "head_sha": "head", "status": "completed", "conclusion": "success",
            "pull_requests": [copy.deepcopy(self.pr)],
        }
        self.jobs = [{"name": "PR validation", "status": "completed", "conclusion": "success"}]

    def test_exact_pr_run_and_gate(self):
        self.assertTrue(gate.qualifying_pr(self.pr, "merged", "base"))
        self.assertTrue(gate.qualifying_run(self.run, self.pr, "base"))
        self.assertTrue(gate.has_required_gate(self.jobs))

    def test_reject_other_commit_base_workflow_and_missing_gate(self):
        self.assertFalse(gate.qualifying_pr(self.pr, "different", "base"))
        self.assertFalse(gate.qualifying_pr(self.pr, "merged", "different"))
        for field, value in [
            ("head_sha", "different"), ("event", "workflow_dispatch"),
            ("path", ".github/workflows/other.yml"), ("conclusion", "cancelled"),
            ("pull_requests", []),
            ("pull_requests", [{"number": 19, "head": {"sha": "head"},
                                "base": {"ref": "main", "sha": "different"}}]),
        ]:
            with self.subTest(field=field):
                self.assertFalse(gate.qualifying_run({**self.run, field: value}, self.pr, "base"))
        self.assertFalse(gate.has_required_gate([]))
        self.assertFalse(gate.has_required_gate([{**self.jobs[0], "conclusion": "skipped"}]))

    def test_verify_rejects_different_tree_and_missing_pr(self):
        responses = [["unused"], "head", "base", "tree"]
        with patch.object(gate, "items", side_effect=[[self.pr], [self.run], self.jobs]):
            with patch.object(gate, "git", side_effect=responses):
                self.assertTrue(gate.verify("owner/repo", "merged", "base", "tree"))
        with patch.object(gate, "items", return_value=[self.pr]):
            with patch.object(gate, "git", side_effect=["", "head", "base", "wrong"]):
                self.assertFalse(gate.verify("owner/repo", "merged", "base", "tree"))
        with patch.object(gate, "items", return_value=[]):
            self.assertFalse(gate.verify("owner/repo", "merged", "base", "tree"))


if __name__ == "__main__":
    unittest.main()
