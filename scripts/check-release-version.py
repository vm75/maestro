#!/usr/bin/env python3
"""Require increasing SemVer on version changes, before merging."""
import os
import re
import subprocess
import sys
import tomllib

SEMVER = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
)


def precedence(version):
    match = SEMVER.fullmatch(version)
    if not match:
        raise ValueError(f"Invalid SemVer: {version}")
    major, minor, patch, pre, _build = match.groups()
    identifiers = []
    for part in pre.split(".") if pre else []:
        if part.isascii() and part.isdigit():
            if len(part) > 1 and part.startswith("0"):
                raise ValueError(f"Invalid numeric prerelease identifier: {part}")
            identifiers.append((0, int(part)))
        else:
            identifiers.append((1, part))
    return (int(major), int(minor), int(patch), pre is None, tuple(identifiers))


def validate(current, previous, tags):
    new = precedence(current)
    old = precedence(previous)
    if current == previous:
        return
    if new <= old:
        raise ValueError(f"Release version must increase: {previous} -> {current}")
    if f"v{current}" in tags:
        raise ValueError(f"Release tag v{current} already exists")
    for tag in tags:
        if not tag.startswith("v"):
            continue
        try:
            prior = precedence(tag[1:])
        except ValueError:
            continue
        if new <= prior:
            raise ValueError(f"New version {current} must exceed existing tag {tag}")


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def main():
    base = os.environ.get("BASE_SHA") or "refs/remotes/origin/main"
    previous = tomllib.loads(git("show", f"{base}:Cargo.toml"))["package"]["version"]
    with open("Cargo.toml", "rb") as source:
        current = tomllib.load(source)["package"]["version"]
    tags = git("tag", "--list").splitlines()
    validate(current, previous, tags)
    print(f"Release version policy passed: {previous} -> {current}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
