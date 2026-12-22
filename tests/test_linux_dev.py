"""Bootstrap command contracts; no package installation, downloads, or live state."""
import json
import hashlib
import io
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import tarfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "scripts/linux-dev.sh"


class LinuxDevTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.log = self.root / "commands.jsonl"
        self.env = dict(os.environ, PATH=f"{self.bin}:/usr/bin:/bin", COMMAND_LOG=str(self.log))
        self.program("sudo")

    def program(self, name, body=""):
        path = self.bin / name
        path.write_text(
            f"#!{sys.executable}\nimport json, os, sys\nfrom pathlib import Path\n"
            "with open(os.environ['COMMAND_LOG'], 'a') as f:\n"
            "    f.write(json.dumps([Path(sys.argv[0]).name, *sys.argv[1:]]) + '\\n')\n"
            + body + "\n"
        )
        path.chmod(0o755)

    def run_shell(self, commands, success=True):
        result = subprocess.run(
            ["bash", "-c", f"source {shlex.quote(str(SCRIPT))}\n"
             f"repo_root={shlex.quote(str(self.root))}\n"
             'tools_dir="$repo_root/.dev-tools"\n' + commands],
            env=self.env, capture_output=True, text=True,
        )
        if success:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0)
        return result

    def commands(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()] if self.log.exists() else []

    def install_packages(self, distro):
        os_release = self.root / "os-release"
        os_release.write_text(distro)
        return self.run_shell(f"install_system_dependencies {shlex.quote(str(os_release))}")

    def test_arch_packages_and_no_partial_database_refresh(self):
        self.install_packages("ID=arch\n")
        command, = self.commands()
        self.assertEqual(command[:4], ["sudo", "pacman", "-S", "--needed"])
        for package in ("base-devel", "python-jinja", "python-yaml", "nodejs", "npm", "iproute2", "iputils"):
            self.assertIn(package, command)

    def test_debian_packages(self):
        self.install_packages("ID=debian\n")
        update, install = self.commands()
        self.assertEqual(update, ["sudo", "apt-get", "update"])
        self.assertEqual(install[:4], ["sudo", "apt-get", "install", "--no-install-recommends"])
        for package in ("build-essential", "python3-jinja2", "python3-yaml", "libssl-dev", "nodejs", "npm"):
            self.assertIn(package, install)

    def test_family_detection_and_managed_tool_preference(self):
        self.program("mise")
        self.program("uv")
        self.install_packages('ID=linuxmint\nID_LIKE="ubuntu debian"\n')
        install = self.commands()[-1]
        for package in ("nodejs", "npm", "python3", "python3-jinja2", "python3-yaml"):
            self.assertNotIn(package, install)
        self.assertIn("nginx", install)

    def test_unknown_distribution_does_not_install(self):
        os_release = self.root / "os-release"
        os_release.write_text("ID=fedora\n")
        result = self.run_shell(f"install_system_dependencies {shlex.quote(str(os_release))}", success=False)
        self.assertIn("Arch and Debian", result.stderr)
        self.assertEqual(self.commands(), [])

    def test_mise_and_uv_toolchains(self):
        self.program("mise", "if 'rustc' in sys.argv: print('rustc 1.85.0 (fixture)')")
        self.program("uv", "if sys.argv[1] == 'venv':\n"
                     "    dest = Path(sys.argv[-1]) / 'bin'\n"
                     "    dest.mkdir(parents=True)\n"
                     "    (dest / 'python3').symlink_to(os.environ['MOCK_PYTHON'])")
        self.program("python3")
        self.env["MOCK_PYTHON"] = str(self.bin / "python3")
        self.run_shell('export PATH="$tools_dir/python/bin:$PATH"\ninstall_toolchains')
        commands = self.commands()
        self.assertEqual(commands[0], ["mise", "install", "rust@stable", "node@22"])
        self.assertIn(["mise", "exec", "rust@stable", "--", "rustc", "--version"], commands)
        self.assertIn(["uv", "venv", "--python", "3.11", str(self.root / ".dev-tools/python")], commands)
        self.assertIn(["uv", "pip", "install", "--python", str(self.root / ".dev-tools/python/bin/python3"),
                       "-r", str(self.root / "requirements.txt")], commands)
        self.assertFalse(any(c[0] in ("sudo", "curl", "rustup") for c in commands))
        self.log.unlink()
        self.run_shell('export PATH="$tools_dir/python/bin:$PATH"\ninstall_toolchains')
        self.assertFalse(any(c[:2] == ["uv", "venv"] for c in self.commands()))

    def test_existing_toolchains_need_no_download(self):
        self.program("rustc", "print('rustc 1.85.0 (fixture)')")
        self.program("cargo")
        self.program("node")
        self.program("npm")
        self.program("python3")
        self.run_shell("install_toolchains")
        self.assertFalse(any(c[0] in ("curl", "rustup", "sudo") for c in self.commands()))

    def test_old_rust_uses_rustup_without_changing_default(self):
        self.program("rustc", "print('rustc 1.85.0 (fixture)' if os.environ.get('RUSTUP_TOOLCHAIN') == 'stable' else 'rustc 1.63.0 (fixture)')")
        for name in ("cargo", "rustup", "node", "npm", "python3"):
            self.program(name)
        self.run_shell("install_toolchains")
        self.assertIn(["rustup", "toolchain", "install", "stable", "--profile", "minimal"], self.commands())
        self.assertFalse(any(c[:2] == ["rustup", "default"] for c in self.commands()))

    def node_archive(self, corrupt=False):
        name = "node-v22.12.0-linux-x64.tar.xz"
        archive = self.root / name
        with tarfile.open(archive, "w:xz") as bundle:
            info = tarfile.TarInfo("node-v22.12.0-linux-x64/bin/node")
            content = b"verified fixture"
            info.size = len(content)
            bundle.addfile(info, io.BytesIO(content))
        checksum = "0" * 64 if corrupt else hashlib.sha256(archive.read_bytes()).hexdigest()
        self.env["NODE_FIXTURE"] = str(archive)
        self.env["NODE_CHECKSUM"] = checksum
        self.program("uname", "print('x86_64')")
        self.program("curl", "import shutil\n"
                     "dest = Path(sys.argv[sys.argv.index('-o') + 1])\n"
                     "if dest.name == 'SHASUMS256.txt':\n"
                     "    dest.write_text(os.environ['NODE_CHECKSUM'] + '  ' + Path(os.environ['NODE_FIXTURE']).name + '\\n')\n"
                     "else:\n"
                     "    shutil.copyfile(os.environ['NODE_FIXTURE'], dest)")

    def test_node_fallback_verifies_archive_before_installing(self):
        self.node_archive()
        self.run_shell("install_node_fallback")
        self.assertEqual((self.root / ".dev-tools/node/bin/node").read_bytes(), b"verified fixture")
        self.assertFalse(any(c[0] == "sudo" for c in self.commands()))

    def test_node_checksum_failure_does_not_install(self):
        self.node_archive(corrupt=True)
        self.run_shell("install_node_fallback", success=False)
        self.assertFalse((self.root / ".dev-tools/node").exists())

    def test_init_runs_setup_and_npm_after_toolchains(self):
        self.program("id", "print('1000')")
        self.program("python3")
        self.program("mise", "import subprocess\n"
                     "if 'rustc' in sys.argv: print('rustc 1.85.0 (fixture)')\n"
                     "if 'bash' in sys.argv:\n"
                     "    sys.exit(subprocess.call(sys.argv[sys.argv.index('--') + 1:]))")
        self.program("setup-fixture")
        scripts = self.root / "scripts"
        scripts.mkdir()
        (scripts / "setup-linux.sh").write_text('#!/bin/bash\nsetup-fixture\n')
        self.run_shell('install_system_dependencies() { sudo fixture-packages; }\nmain init')
        commands = self.commands()
        packages = commands.index(["sudo", "fixture-packages"])
        toolchains = commands.index(["mise", "install", "rust@stable", "node@22"])
        setup = commands.index(["setup-fixture"])
        npm = commands.index(["mise", "exec", "node@22", "--", "npm", "--prefix", str(self.root / "linux-web"), "ci"])
        self.assertLess(packages, toolchains)
        self.assertLess(toolchains, setup)
        self.assertLess(setup, npm)

    def test_node_version_boundaries(self):
        # Use real Node, if installed, to evaluate the exact Vite version check.
        for version, accepted in [("18.20.0", False), ("20.18.0", False), ("20.19.0", True),
                                  ("22.11.0", False), ("22.12.0", True), ("24.0.0", True)]:
            self.program("node", "os.execv('/usr/bin/node', ['node', '-e', "
                         + repr(f"Object.defineProperty(process.versions, 'node', {{value: '{version}'}}); ")
                         + " + sys.argv[2]])")
            self.program("npm")
            if not Path("/usr/bin/node").exists():
                self.skipTest("Node is not installed")
            self.run_shell("check_node", success=accepted)

    def test_run_builds_ui_then_uses_mise_rust(self):
        self.program("id", "print('1000')")
        self.program("mise", "if 'rustc' in sys.argv: print('rustc 1.85.0 (fixture)')")
        self.run_shell("main run")
        commands = self.commands()
        build = ["mise", "exec", "node@22", "--", "npm", "--prefix", str(self.root / "linux-web"), "run", "build"]
        serve = next(c for c in commands if "serve" in c)
        self.assertLess(commands.index(build), commands.index(serve))
        self.assertEqual(serve[:6], ["mise", "exec", "rust@stable", "--", "cargo", "run"])
        self.assertIn("linux-ui", serve)
        self.assertNotIn("--test-mode", serve)

    def test_debug_ui_task_uses_managed_node_without_starting_server(self):
        self.program("id", "print('1000')")
        self.program("mise")
        self.run_shell("main build-ui")
        self.assertIn(["mise", "exec", "node@22", "--", "npm", "--prefix",
                       str(self.root / "linux-web"), "run", "build"], self.commands())
        self.assertFalse(any("cargo" in c or c[0] == "sudo" for c in self.commands()))

    def test_helper_build_before_sudo_and_without_ui(self):
        self.program("id", "print('1000')")
        self.program("mise", "if 'rustc' in sys.argv: print('rustc 1.85.0 (fixture)')")
        self.run_shell("main init-helper")
        commands = self.commands()
        build = next(c for c in commands if "build" in c)
        install = next(c for c in commands if c[0] == "sudo" and "install" in c)
        self.assertIn("maestro-admin", build)
        self.assertIn("linux", build)
        self.assertNotIn("linux-ui", build)
        self.assertLess(commands.index(build), commands.index(install))
        self.assertEqual(install, ["sudo", "--", "/bin/bash", str(self.root / "scripts/linux-helper.sh"),
                                   "install", str(self.root / "target/debug/maestro-admin")])
        self.assertIn(["sudo", "-n", "-l", "-u", "root", "--", "/usr/local/libexec/maestro-admin"], commands)
        self.assertFalse(any("npm" in c for c in commands))

    def test_remove_helper_does_not_build_or_install_packages(self):
        self.program("id", "print('1000')")
        self.run_shell("main remove-helper")
        self.assertEqual(self.commands(), [["id", "-u"], ["sudo", "--", "/bin/bash",
                         str(self.root / "scripts/linux-helper.sh"), "remove"]])

    def test_root_is_rejected_before_any_changes(self):
        self.program("id", "print('0')")
        result = self.run_shell("main init", success=False)
        self.assertIn("non-root", result.stderr)
        self.assertEqual(self.commands(), [["id", "-u"]])

    def test_setup_with_installed_dehydrated_creates_directories_and_preserves_files(self):
        # Run setup in a fresh temporary repository with dehydrated installed.
        # Its executable and hook live directly under the native state root.
        scripts = self.root / "scripts"
        scripts.mkdir()
        shutil.copyfile(SCRIPT.with_name("setup-linux.sh"), scripts / "setup-linux.sh")
        (scripts / "dehydrated-dns01-hook.sh").write_text("bundled hook\n")
        (scripts / "linux-init.py").write_text("init adapter\n")
        for name in ("cargo", "nginx", "curl", "dehydrated"):
            self.program(name)
        self.program("python3", "if len(sys.argv) > 3 and sys.argv[1].endswith('render-nginx-config.py'):\n"
                     "    nginx = Path(sys.argv[3])\n"
                     "    (nginx / 'certs/default').mkdir(parents=True)\n"
                     "    (nginx / 'nginx.conf').write_text('rendered nginx config')")
        self.program("openssl", "if sys.argv[1] == 'rand': print('test-token-' + 'a' * 40)\n"
                     "if sys.argv[1] == 'req':\n"
                     "    for flag in ('-keyout', '-out'):\n"
                     "        Path(sys.argv[sys.argv.index(flag) + 1]).write_text('certificate fixture')")
        setup = f"bash {shlex.quote(str(scripts / 'setup-linux.sh'))}"
        self.run_shell(setup)
        state = self.root / "data/linux"
        hook = state / "dehydrated-dns01-hook.sh"
        self.assertEqual(hook.read_text(), "bundled hook\n")
        config = state / "maestro.yaml"
        original_config = config.read_bytes()
        self.assertIn(b"version: 1", original_config)
        self.assertIn(b'listen: "127.0.0.1:3030"', original_config)
        self.assertIn(f'token_file: "{state}/token"'.encode(), original_config)
        self.assertIn(f'state_dir: "{state}"'.encode(), original_config)
        self.assertEqual((state / "token").read_text().strip(), "test-token-" + "a" * 40)
        self.assertEqual((state / "token").stat().st_mode & 0o777, 0o600)
        self.assertEqual(state.stat().st_mode & 0o777, 0o700)
        self.assertTrue((state / "init.d/S80nginx").exists())
        hook.write_text("operator hook\n")
        self.run_shell(setup)
        self.assertEqual(config.read_bytes(), original_config)
        self.assertEqual(hook.read_text(), "operator hook\n")
        self.assertFalse(any(c[0] == "curl" for c in self.commands()))

 
class GuidedLinuxInstallerTest(unittest.TestCase):
    """Exercise the actual backend planner without touching host state."""

    def plan(self, backends, distribution, helper="keep"):
        script = SCRIPT.with_name("install-linux.sh").read_text()
        # Execute the bounded planner block only, with a fixture distribution.
        start = script.index("# Explicit backend preparation")
        end = script.index("cat <<PLAN", start)
        block = script[start:end]
        with tempfile.TemporaryDirectory() as directory:
            os_release = Path(directory) / "os-release"
            os_release.write_text(f"ID={distribution}\n")
            block = block.replace("/etc/os-release", shlex.quote(str(os_release)))
            return subprocess.run(
                ["bash", "-c", 'set -eu\nbackends=$1\nhelper_mode=$2\nlinger=0\n'
                 + block + '\nprintf "%s\\n" "$manager" "${packages[*]}" "${groups[*]}" "${units[*]}" "$linger"\n',
                 "planner", backends, helper],
                capture_output=True, text=True,
            )

    def test_installer_shell_syntax(self):
        subprocess.run(["bash", "-n", str(SCRIPT.with_name("install-linux.sh"))], check=True)

    def test_debian_all_backends(self):
        result = self.plan("all", "debian", "install")
        self.assertEqual(result.returncode, 0, result.stderr)
        manager, packages, groups, units, linger = result.stdout.splitlines()
        self.assertEqual(manager, "apt")
        self.assertTrue({"dbus-user-session", "sudo", "podman", "docker-cli",
                         "incus", "libvirt-daemon-system", "samba", "nfs-kernel-server"}
                        .issubset(packages.split()))
        self.assertEqual(set(groups.split()), {"docker", "libvirt", "incus-admin"})
        self.assertEqual(set(units.split()), {"docker.socket", "docker.service", "libvirtd.socket", "incus.socket"})
        self.assertEqual(linger, "1")

    def test_ubuntu_docker_and_arch_podman(self):
        ubuntu = self.plan("docker", "ubuntu")
        self.assertEqual(ubuntu.returncode, 0, ubuntu.stderr)
        self.assertIn("docker-compose-v2", ubuntu.stdout)
        self.assertNotIn("docker-cli", ubuntu.stdout)
        arch = self.plan("podman", "arch")
        self.assertEqual(arch.returncode, 0, arch.stderr)
        self.assertIn("pacman", arch.stdout)
        self.assertIn("podman-compose", arch.stdout)
        self.assertNotIn("dbus-user-session", arch.stdout)

    def test_invalid_and_minimal_selections(self):
        for backends, distribution in [("docker,docker", "debian"), ("bogus", "arch"), ("all", "fedora")]:
            self.assertNotEqual(self.plan(backends, distribution).returncode, 0)
        minimal = self.plan("none", "fedora")
        self.assertEqual(minimal.returncode, 0, minimal.stderr)
        self.assertEqual(minimal.stdout.splitlines(), ["none", "", "", "", "0"])



class LinuxInstallerServiceTest(unittest.TestCase):
    """Exercise the actual installer service helpers with no real systemd or root writes."""

    def test_user_service_activation_and_rollback(self):
        installer = SCRIPT.with_name("install-linux.sh")
        for scenario in ("fresh", "upgrade", "migration", "failure", "shadowed"):
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                (root / "bin").mkdir()
                (root / "units").mkdir()
                (root / "release").write_text("new binary")
                if scenario in ("upgrade", "migration", "failure"):
                    (root / "bin/maestro").write_text("old binary")
                if scenario == "upgrade":
                    (root / "units/maestro.service").write_text("old user unit")
                if scenario in ("migration", "failure"):
                    (root / "legacy.service").write_text("old system unit")
                commands = r'''
source "$INSTALLER"
set -euo pipefail
account=workload
uid=1234
home=/home/workload
config=/home/workload/.config/maestro/maestro.yaml
installed="$LAB/bin/maestro"
binary="$LAB/release"
service="$LAB/units/maestro.service"
legacy_service="$LAB/legacy.service"
log="$LAB/commands"
loginctl() { echo "loginctl $*" >> "$log"; }
systemctl() {
  echo "system $*" >> "$log"
  return 0
}
user_systemctl() {
  echo "user $*" >> "$log"
  case "$1" in
    show)
      case "$SCENARIO" in
        upgrade) echo "$service" ;;
        shadowed) echo /home/workload/.config/systemd/user/maestro.service ;;
      esac ;;
    is-enabled|is-active) [[ "$SCENARIO" == upgrade || "$1" == is-active && -e "$service" && "$SCENARIO" != failure ]] ;;
    restart) [[ "$SCENARIO" != failure ]] ;;
    *) return 0 ;;
  esac
}
# The fixture runs unprivileged; only the ownership flags are mocked.
install() { shift 4; command install "$@"; }
prepare_user_manager
install_maestro_service
'''
                result = subprocess.run(
                    ["bash", "-c", commands],
                    env=dict(os.environ, INSTALLER=str(installer), LAB=temp, SCENARIO=scenario),
                    text=True, capture_output=True,
                )
                log = (root / "commands").read_text().splitlines()
                self.assertEqual(log[:3], [
                    "loginctl enable-linger workload",
                    "system start user@1234.service",
                    "user daemon-reload",
                ])
                if scenario == "shadowed":
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse((root / "units/maestro.service").exists())
                    self.assertFalse((root / "bin/maestro").exists())
                    self.assertNotIn("user restart maestro.service", log)
                    continue
                if scenario == "failure":
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual((root / "bin/maestro").read_text(), "old binary")
                    self.assertEqual((root / "legacy.service").read_text(), "old system unit")
                    self.assertFalse((root / "units/maestro.service").exists())
                    self.assertIn("user disable maestro.service", log)
                    self.assertIn("system enable maestro.service", log)
                    self.assertIn("system start maestro.service", log)
                    continue
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual((root / "bin/maestro").read_text(), "new binary")
                unit = (root / "units/maestro.service").read_text()
                self.assertIn("ConditionUser=workload\n", unit)
                self.assertIn("WantedBy=default.target\n", unit)
                self.assertIn("Environment=XDG_RUNTIME_DIR=/run/user/1234\n", unit)
                self.assertIn("Environment=DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1234/bus\n", unit)
                self.assertNotIn("\nUser=", unit)
                self.assertNotIn("\nGroup=", unit)
                self.assertIn("user enable maestro.service", log)
                self.assertIn("user restart maestro.service", log)
                self.assertNotIn("system enable maestro.service", log)
                if scenario == "migration":
                    self.assertLess(log.index("system disable --now maestro.service"),
                                    log.index("user restart maestro.service"))
                    self.assertFalse((root / "legacy.service").exists())


if __name__ == "__main__":
    unittest.main()
