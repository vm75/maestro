#!/usr/bin/env python3
"""Select PR suites from the tested merge result."""
import copy
import os
import subprocess
import sys
import tomllib
import unittest

BACKENDS = {"router", "linux_native"}
SUITES = BACKENDS | {"router_ui", "linux_ui", "packaging", "lab", "linux_dev", "rust_format", "version", "nginx", "podman"}
ALL = SUITES | {"lint"}
WORKFLOWS = {name.replace("_", "-") + ".yml": {name} for name in SUITES}
WORKFLOWS.update({"ci.yml": SUITES, "lint.yml": set(), "auto-release.yml": {"version"},
                  "release.yml": {"router", "packaging", "version", "linux_native", "linux_dev"}})
CARGO = {"Cargo.toml", "Cargo.lock"}
LINUX_PREFIXES = ("src/core/declarative/", "src/core/monitor/")
LINUX_FILES = {
    "src/core/jobs.rs", "src/core/linux_config.rs", "src/core/monitor.rs",
    "src/api/linux_session_store.rs", "src/api/linux_shared.rs", "src/api/linux_ui.rs",
    "src/api/mcp.rs", "src/api/sessions.rs", "src/api/terminal.rs", "src/api/tools.rs",
    "src/platforms/admin.rs", "src/platforms/admin_network.rs", "src/platforms/admin_packages.rs",
    "src/platforms/admin_reference.rs", "src/platforms/admin_reference_shares.rs",
    "src/platforms/admin_shares.rs", "src/platforms/package_updates.rs", "src/platforms/systemd.rs",
    "src/bin/maestro-admin.rs", "src/bin/maestro-mcp-stdio.rs",
}
ROUTER_SCRIPTS = {
    "scripts/S99maestro", "scripts/setup-merlin.sh", "scripts/install-merlin.sh",
    "scripts/dehydrated-dns01-hook.sh", "scripts/package-ipk.sh",
    "scripts/package-release.sh", "scripts/test-package-ipk.sh",
}
LINUX_SCRIPTS = {
    "scripts/install-linux.sh", "scripts/install-linux-release.sh", "scripts/setup-linux.sh", "scripts/linux-init.py",
    "scripts/linux-helper.sh", "scripts/linux-dev.sh", "scripts/test-linux.sh",
    "scripts/test-linux-integration.sh",
}


def without_own_version(path, data):
    data = copy.deepcopy(data)
    if path == "Cargo.toml":
        package = data["package"]
    else:
        packages = [p for p in data["package"] if p["name"] == "maestro"]
        if len(packages) != 1:
            raise ValueError("expected exactly one Maestro lockfile entry")
        package = packages[0]
    del package["version"]
    return data


def git(*args):
    return subprocess.check_output(["git", *args])


def version_only_cargo(base, paths):
    for path in CARGO & set(paths):
        try:
            before = tomllib.loads(git("show", f"{base}:{path}").decode())
            after = tomllib.loads(git("show", f"HEAD:{path}").decode())
            if without_own_version(path, before) != without_own_version(path, after):
                return False
        except (subprocess.CalledProcessError, ValueError, KeyError, TypeError):
            return False
    return True


def check_version():
    with open("Cargo.toml", "rb") as source:
        version = tomllib.load(source)["package"]["version"]
    with open("Cargo.lock", "rb") as source:
        locked = [p["version"] for p in tomllib.load(source)["package"] if p["name"] == "maestro"]
    if locked != [version]:
        raise ValueError("Cargo.toml and Cargo.lock versions do not match")
    print(f"Maestro version: {version}")


def select(paths, version_only=False):
    selected = set()
    for path in paths:
        if path.startswith("docs/") or path.endswith(".md") or path == "LICENSE":
            continue
        if path.startswith(".github/workflows/"):
            selected |= {"lint"} | WORKFLOWS.get(path.rsplit("/", 1)[-1], SUITES)
        elif path.startswith(".github/") or path == "scripts/ci-scope.py":
            selected |= ALL
        elif path in CARGO:
            selected.add("version")
            if not version_only:
                selected |= BACKENDS | {"rust_format", "packaging", "lab", "podman"}
        elif path == "build.rs":
            selected |= BACKENDS | {"rust_format"}
        elif path == "scripts/test-podman-offline.sh":
            selected.add("podman")
        elif path in LINUX_FILES or path.startswith(LINUX_PREFIXES):
            selected |= {"linux_native", "rust_format"}
            if path.startswith(("src/core/declarative/quadlet", "src/core/declarative/native_inventory",
                                "src/core/declarative/container_health")):
                selected.add("podman")
        elif path.startswith("src/") or (path.startswith("tests/") and path.endswith(".rs")):
            # Router modules also compile in Linux unless explicitly feature-gated.
            selected |= BACKENDS | {"rust_format"}
            if path.startswith(("src/api/nginx", "src/nginx_", "src/modules/nginx")) or path in {
                "src/platforms/asus_ui.rs", "src/api/mod.rs",
            }:
                selected.add("router_ui")
        elif path.startswith("web/") or path in {"scripts/build-web-ui.py", "scripts/test-web-ui.mjs",
                                                "scripts/test-nginx-ui.mjs"}:
            selected.add("router_ui")
        elif path.startswith("linux-web/") or path == "scripts/test-linux-ui.mjs":
            selected |= {"linux_ui", "linux_native"}
        elif path.startswith("config/nginx/tests/"):
            selected.add("nginx")
        elif path.startswith("config/nginx/") or path == "scripts/render-nginx-config.py":
            selected |= BACKENDS | {"nginx", "router_ui"}
        elif path.startswith("config/"):
            selected |= BACKENDS | {"packaging", "lab"}
        elif path.startswith("test-fixtures/"):
            selected |= BACKENDS | {"lab"}
        elif path.startswith("lab/") or path in {"tests/test_lab_aarch64.sh", "tests/test_lab_provisioning.sh"}:
            selected.add("lab")
        elif path in ROUTER_SCRIPTS:
            selected.add("packaging")
            if path in {"scripts/setup-merlin.sh", "scripts/package-ipk.sh"}:
                selected.add("lab")
        elif path in LINUX_SCRIPTS or path in {"requirements.txt", "tests/test_linux_dev.py"}:
            selected |= {"linux_dev", "linux_native"}
            if path == "requirements.txt":
                selected.add("nginx")
        elif path in {"scripts/auto-release.py", "scripts/tests/test_auto_release.py",
                      "scripts/verify-release-pr.py", "scripts/check-release-version.py",
                      "scripts/tests/test_release_validation.py"}:
            selected.add("version")
        else:
            selected |= ALL
    return selected


class ScopeTests(unittest.TestCase):
    def test_docs(self):
        self.assertEqual(select(["README.md", "docs/example.txt", "linux-web/PORTING.md"]), set())

    def test_version_only_and_dependency_change(self):
        self.assertEqual(select(CARGO, True), {"version"})
        self.assertEqual(select(CARGO), BACKENDS | {"version", "rust_format", "packaging", "lab", "podman"})
        manifest = {"package": {"name": "maestro", "version": "1.0.0"}, "dependencies": {"tokio": "1"}}
        other = copy.deepcopy(manifest)
        other["package"]["version"] = "1.0.1"
        self.assertEqual(without_own_version("Cargo.toml", manifest), without_own_version("Cargo.toml", other))
        other["dependencies"]["tokio"] = "2"
        self.assertNotEqual(without_own_version("Cargo.toml", manifest), without_own_version("Cargo.toml", other))
        lock = {"package": [{"name": "maestro", "version": "1.0.0"}, {"name": "tokio", "version": "1.0.0"}]}
        other = copy.deepcopy(lock)
        other["package"][0]["version"] = "1.0.1"
        self.assertEqual(without_own_version("Cargo.lock", lock), without_own_version("Cargo.lock", other))
        other["package"][1]["version"] = "1.1.0"
        self.assertNotEqual(without_own_version("Cargo.lock", lock), without_own_version("Cargo.lock", other))

    def test_components(self):
        for path, expected in [
            ("web/src/js/navigation.js", {"router_ui"}),
            ("linux-web/src/App.svelte", {"linux_ui", "linux_native"}),
            ("scripts/S99maestro", {"packaging"}),
            ("lab/aarch64/init.sh", {"lab"}),
            ("src/core/declarative/apply.rs", {"linux_native", "rust_format"}),
            ("src/main.rs", BACKENDS | {"rust_format"}),
            ("config/nginx/settings/sites.yaml", BACKENDS | {"nginx", "router_ui"}),
            ("config/nginx/tests/test_policies.py", {"nginx"}),
            ("scripts/test-podman-offline.sh", {"podman"}),
            ("src/core/declarative/quadlet/runtime.rs", {"linux_native", "rust_format", "podman"}),
            ("scripts/test-nginx-ui.mjs", {"router_ui"}),
            ("src/api/nginx.rs", BACKENDS | {"rust_format", "router_ui"}),
            ("scripts/verify-release-pr.py", {"version"}),
            ("scripts/auto-release.py", {"version"}),
        ]:
            with self.subTest(path=path):
                self.assertEqual(select([path]), expected)
        self.assertEqual(select(["src/main.rs", "web/index.html", "Cargo.toml"], True),
                         BACKENDS | {"rust_format", "router_ui", "version"})

    def test_workflows_and_fallback(self):
        for workflow, suites in WORKFLOWS.items():
            self.assertEqual(select([".github/workflows/" + workflow]), suites | {"lint"})
        for path in ["scripts/ci-scope.py", ".github/actions/setup-nginx/action.yml",
                     ".github/workflows/new.yml", "unknown.txt"]:
            self.assertEqual(select([path]), ALL)


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        unittest.main(argv=[sys.argv[0]])
    elif sys.argv[1:] == ["--check-version"]:
        check_version()
    else:
        if os.environ["EVENT_NAME"] == "workflow_dispatch":
            selected = ALL
        else:
            base = os.environ["BASE_SHA"]
            if not base:
                sys.exit("Missing pull request base SHA")
            # Include both sides of renames and compare the merge-result tree.
            changed = git("diff", "--name-only", "--no-renames", "-z", base, "HEAD", "--")
            paths = [os.fsdecode(path) for path in changed.split(b"\0") if path]
            selected = select(paths, version_only_cargo(base, paths))
        for name in sorted(ALL):
            print(f"{name}={'true' if name in selected else 'false'}")
