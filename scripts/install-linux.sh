#!/usr/bin/env bash
# Install native Linux release files without downloading or running from the daemon.
# Keep service activation independently testable with mocked systemd commands.
user_systemctl() {
  local runtime="/run/user/$uid"
  as_workload env XDG_RUNTIME_DIR="$runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" systemctl --user "$@"
}

prepare_user_manager() {
  if [[ ${user_mode:-0} == 1 || ${upgrade:-0} == 1 ]]; then
    user_systemctl daemon-reload
    return
  fi
  loginctl enable-linger "$account" &&
    systemctl start "user@$uid.service" &&
    user_systemctl daemon-reload
}

install_maestro_service() (
  # Stage each file on its destination filesystem. Enabling is scoped to the
  # workload user's manager.
  local bin_dir unit_dir fragment had_bin=0 had_service=0
  local was_enabled=0 was_active=0 legacy_enabled=0 legacy_active=0 had_helper=0 helper_replaced=0
  local helper_backup= had_rule=0
  local rule_backup= xdg_environment= unset_environment=XDG_STATE_HOME
  local -a owner=(-o root -g root)
  if [[ ${user_mode:-0} == 1 ]]; then
    owner=()
    xdg_environment="Environment=XDG_CONFIG_HOME=${XDG_CONFIG_HOME:-$home/.config}"
  else
    unset_environment="XDG_CONFIG_HOME $unset_environment"
  fi
  fragment=$(user_systemctl show -p FragmentPath --value maestro.service)
  [[ -z "$fragment" || "$fragment" == "$service" ]] ||
    { echo "Refusing to override another user maestro.service: $fragment" >&2; exit 1; }
  if [[ ${upgrade:-0} == 1 && "$fragment" != "$service" ]]; then
    echo "The managed Maestro service is missing; run the release installer again." >&2
    exit 1
  fi
  bin_dir=$(mktemp -d "$(dirname -- "$installed")/.maestro-install.XXXXXX")
  trap 'rm -rf -- "$bin_dir"' EXIT
  unit_dir=$(mktemp -d "$(dirname -- "$service")/.maestro-install.XXXXXX")
  trap 'rm -rf -- "$bin_dir" "$unit_dir"' EXIT
  if [[ -e "$installed" || -L "$installed" ]]; then
    [[ -f "$installed" && ! -L "$installed" ]] || { echo "Unsafe binary target" >&2; exit 1; }
    cp -p -- "$installed" "$bin_dir/previous"
    had_bin=1
  fi
  if [[ -e "$service" ]]; then
    cp -p -- "$service" "$unit_dir/previous"
    had_service=1
  fi
  if user_systemctl is-enabled --quiet maestro.service; then was_enabled=1; fi
  if user_systemctl is-active --quiet maestro.service; then was_active=1; fi
  if [[ -e "$legacy_service" ]]; then
    if systemctl is-enabled --quiet maestro.service; then legacy_enabled=1; fi
    if systemctl is-active --quiet maestro.service; then legacy_active=1; fi
  fi
  if [[ -n ${staged_helper:-} && -e "$installed_helper" ]]; then
    helper_backup="$(dirname -- "$staged_helper")/previous"
    cp -p -- "$installed_helper" "$helper_backup"
    had_helper=1
  fi
  if [[ -n ${staged_rule:-} && -e "$rule" ]]; then
    rule_backup=$staged_rule.previous
    cp -p -- "$rule" "$rule_backup"
    had_rule=1
  fi
  install "${owner[@]}" -m 0755 -- "$binary" "$bin_dir/next"
  cat > "$unit_dir/next" <<SERVICE
# Managed by Maestro Linux installer
[Unit]
Description=Maestro Linux host manager
ConditionUser=$account
[Service]
Type=notify
NotifyAccess=main
TimeoutStartSec=90s
WorkingDirectory=$home
Environment=HOME=$home
Environment=XDG_RUNTIME_DIR=/run/user/$uid
Environment=DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$uid/bus
# Match the installer configuration check and previous system service defaults.
$xdg_environment
UnsetEnvironment=$unset_environment
ExecStart=$installed --config $config --linux-mode serve
Restart=on-failure
RestartSec=5s
# The optional restricted sudo helper requires setuid escalation.
NoNewPrivileges=no
UMask=0077
[Install]
WantedBy=default.target
SERVICE
  chmod 0644 "$unit_dir/next"

  activate() {
    # Stop the previous system service before starting the user service.
    if [[ -e "$legacy_service" ]]; then
      systemctl disable --now maestro.service || return 1
    fi
    if [[ -n ${staged_helper:-} ]] &&
      { [[ ${upgrade:-0} != 1 ]] || { ((had_helper)) && [[ -f "$installed_helper" && ! -L "$installed_helper" ]]; }; }; then
      mv -fT -- "$staged_helper" "$installed_helper" || return 1
      helper_replaced=1
    fi
    if [[ -n ${staged_rule:-} ]]; then
      mv -fT -- "$staged_rule" "$rule" || return 1
    fi
    mv -fT -- "$bin_dir/next" "$installed" &&
      mv -fT -- "$unit_dir/next" "$service" &&
      user_systemctl daemon-reload || return 1
    if [[ ${upgrade:-0} != 1 ]]; then
      user_systemctl enable maestro.service || return 1
    elif ((!was_active && !${restart_on_upgrade:-0})); then
      return 0
    fi
    # Type=notify keeps the start job pending until Maestro has bound its listener.
    user_systemctl restart maestro.service && user_systemctl is-active --quiet maestro.service
  }
  if ! activate; then
    echo "User service start failed; rolling back binary and unit" >&2
    user_systemctl stop maestro.service || true
    if ((!was_enabled)); then user_systemctl disable maestro.service || true; fi
    if ((had_bin)); then mv -f -- "$bin_dir/previous" "$installed"; else rm -f -- "$installed"; fi
    if ((had_service)); then mv -f -- "$unit_dir/previous" "$service"; else rm -f -- "$service"; fi
    if ((helper_replaced)) && { [[ ${upgrade:-0} != 1 ]] || [[ -f "$installed_helper" && ! -L "$installed_helper" ]]; }; then
      if ((had_helper)); then mv -fT -- "$helper_backup" "$installed_helper"; else rm -f -- "$installed_helper"; fi
    fi
    if [[ -n ${staged_rule:-} ]]; then
      if ((had_rule)); then mv -fT -- "$rule_backup" "$rule"; else rm -f -- "$rule"; fi
    fi
    user_systemctl daemon-reload || true
    if ((was_enabled)); then user_systemctl enable maestro.service || true; fi
    if ((was_active)); then user_systemctl start maestro.service || true; fi
    if ((legacy_enabled)); then systemctl enable maestro.service || true; fi
    if ((legacy_active)); then systemctl start maestro.service || true; fi
    exit 1
  fi
  if [[ -e "$legacy_service" ]]; then
    rm -- "$legacy_service"
    systemctl daemon-reload
  fi
)

# Sourcing exposes only the service helpers for isolated tests.
if [[ "${BASH_SOURCE[0]}" != "$0" ]]; then return; fi
set -euo pipefail
umask 077

usage() {
  echo "Usage: install-linux.sh --user ACCOUNT --config /absolute/maestro.yaml --binary /path/to/release"
  echo "       [--user-mode | --helper /path/to/maestro-admin | --remove-helper]"
  echo "       [--initialize-config] [--dry-run] [--yes]"
  echo "       [--upgrade]"
  echo "       (System installs enable lingering automatically.)"
  echo "       [--backends all|podman,docker,virtualization,incus,samba,nfs] [--skip-packages]"
}
account= config= binary= helper= helper_mode=keep
staged_helper= staged_rule=
yes=0 dry=0 initialize=0 skip_packages=0 user_mode=0 upgrade=0 restart_on_upgrade=0
backends=none
while (($#)); do
  case "$1" in
    --user|--config|--binary|--helper|--backends)
      flag=$1; shift
      (($#)) || { echo "Missing value: $flag" >&2; exit 2; }
      case "$flag" in
        --user) account=$1 ;; --config) config=$1 ;;
        --binary) binary=$1 ;; --helper) helper=$1 ;;
        --backends) backends=$1 ;;
      esac ;;
    --with-helper)
      [[ "$helper_mode" == keep ]] || exit 2
      helper_mode=install ;;
    --remove-helper)
      [[ "$helper_mode" == keep ]] || exit 2
      helper_mode=remove ;;
    --initialize-config) initialize=1 ;;
    --user-mode) user_mode=1 ;;
    --upgrade) upgrade=1 ;;
    --restart-on-upgrade) restart_on_upgrade=1 ;;
    --skip-packages) skip_packages=1 ;;
    --enable-linger) ;; # Accepted for compatibility; always enabled.
    --dry-run) dry=1 ;;
    --yes) yes=1 ;;
    --help|-h) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage; exit 2 ;;
  esac
  shift
done

[[ "$account" =~ ^[a-z_][a-z0-9_-]{0,31}$ && "$account" != root ]] ||
  { echo "Use an existing non-root workload account" >&2; exit 2; }
[[ "$config" =~ ^/[A-Za-z0-9_./+-]+$ && "$config" != *"/../"* ]] ||
  { echo "Config must be a safe absolute path" >&2; exit 2; }
[[ "$binary" = /* && -f "$binary" && ! -L "$binary" ]] ||
  { echo "A release binary is required" >&2; exit 2; }
if ((!user_mode)) && [[ "$helper_mode" == keep ]] && { ((!upgrade)) || [[ -n "$helper" ]]; }; then
  helper_mode=install
fi
[[ "$helper_mode" != install || ( "$helper" = /* && -f "$helper" && ! -L "$helper" ) ]] ||
  { echo "System installation requires --helper with an absolute path to the helper binary" >&2; exit 2; }

# Adjacent checksums check local bundle integrity, not publisher authenticity.
check_binary() {
  local input=$1 expected filename actual base
  base=$(basename -- "$input")
  [[ -f "$input.sha256" && ! -L "$input.sha256" ]] || {
    echo "Missing adjacent checksum: $input.sha256" >&2; exit 1;
  }
  read -r expected filename < "$input.sha256" || true
  [[ "$filename" == "$base" && "$expected" =~ ^[a-fA-F0-9]{64}$ ]] ||
    { echo "Unexpected checksum contents" >&2; exit 1; }
  actual=$(sha256sum -- "$input" | cut -d' ' -f1)
  [[ "$actual" == "$expected" ]] || { echo "Checksum mismatch" >&2; exit 1; }
  printf '%s' "$actual"
}
sha=$(check_binary "$binary")
helper_sha=none
if [[ "$helper_mode" == install ]]; then helper_sha=$(check_binary "$helper"); fi

uid=$(id -u "$account" 2>/dev/null) || { echo "Missing account" >&2; exit 1; }
gid=$(id -g "$account")
group=$(id -gn "$account")
home=$(getent passwd "$account" | cut -d: -f6)
[[ "$uid" =~ ^[0-9]+$ && "$uid" != 0 && "$gid" =~ ^[0-9]+$ &&
   "$group" =~ ^[a-z_][a-z0-9_-]{0,31}$ &&
   "$home" =~ ^/[A-Za-z0-9_./+-]+$ ]] ||
  { echo "Invalid account identity or home directory" >&2; exit 1; }
[[ "$config" == *.yaml || "$config" == *.yml ]] ||
  { echo "Linux installation requires the native YAML authority" >&2; exit 1; }
if ((user_mode)); then
  [[ "$EUID" == "$uid" && "$helper_mode" == keep && -z "$helper" && "$backends" == none ]] ||
    { echo "User mode must run as the workload account and cannot install a helper or backends" >&2; exit 1; }
elif ((!dry && EUID != 0)); then
  echo "System installation must run as root" >&2
  exit 1
fi

as_workload() {
  if ((EUID == uid)); then
    if [[ ${user_mode:-0} == 1 ]]; then
      env -u XDG_STATE_HOME HOME="$home" "$@"
    else
      env -u XDG_STATE_HOME -u XDG_CONFIG_HOME HOME="$home" "$@"
    fi
  elif ((EUID == 0)); then
    runuser -u "$account" -- env -u XDG_STATE_HOME -u XDG_CONFIG_HOME HOME="$home" "$@"
  else
    echo "Validate as root or the selected workload account" >&2; return 1
  fi
}
config_exists=0
if [[ -e "$config" || -L "$config" ]]; then
  config_exists=1
  [[ -f "$config" && ! -L "$config" && $(stat -c %u -- "$config") == "$uid" ]] ||
    { echo "Private workload-owned YAML configuration is required" >&2; exit 1; }
  mode=$(stat -c %a -- "$config")
  [[ "$mode" =~ ^[0-7]{3,4}$ ]] && (( (8#$mode & 077) == 0 )) ||
    { echo "Configuration must not be readable by group or others" >&2; exit 1; }
  config_parent=$(dirname -- "$config")
  [[ -d "$config_parent" && ! -L "$config_parent" && $(stat -c %u -- "$config_parent") == "$uid" ]] ||
    { echo "Configuration directory must be private and workload-owned" >&2; exit 1; }
  parent_mode=$(stat -c %a -- "$config_parent")
  (( (8#$parent_mode & 077) == 0 )) ||
    { echo "Configuration directory must be owner-only" >&2; exit 1; }
  as_workload "$binary" --config "$config" --linux-mode check-config
else
  ((initialize)) || { echo "Missing YAML; use --initialize-config for explicit private initialization" >&2; exit 1; }
  # Check that this is a Linux build supporting the initializer, without writes.
  as_workload "$binary" --config "$config" init-linux-config --help >/dev/null
fi

installed=/usr/local/bin/maestro
service=/etc/systemd/user/maestro.service
legacy_service=/etc/systemd/system/maestro.service
owner_uid=0
if ((user_mode)); then
  installed="$home/.local/bin/maestro"
  service="${XDG_CONFIG_HOME:-$home/.config}/systemd/user/maestro.service"
  [[ "$service" =~ ^/[A-Za-z0-9_./+-]+$ ]] ||
    { echo "Invalid user systemd unit directory" >&2; exit 1; }
  legacy_service=
  owner_uid=$uid
  if grep -Fxq "ConditionUser=$account" /etc/systemd/user/maestro.service /etc/systemd/system/maestro.service 2>/dev/null ||
    grep -Fxq "User=$account" /etc/systemd/system/maestro.service 2>/dev/null; then
    echo "A system installation already exists for this account" >&2
    exit 1
  fi
fi
for unit_path in "$service" "$legacy_service"; do
  if [[ -e "$unit_path" || -L "$unit_path" ]]; then
    [[ -f "$unit_path" && ! -L "$unit_path" && $(stat -c %u -- "$unit_path") == "$owner_uid" ]] ||
      { echo "Unsafe existing service: $unit_path" >&2; exit 1; }
    grep -Fxq '# Managed by Maestro Linux installer' "$unit_path" ||
      { echo "Refusing to overwrite a foreign maestro.service: $unit_path" >&2; exit 1; }
    if [[ "$unit_path" == "$legacy_service" ]]; then
      grep -Fxq "User=$account" "$unit_path" ||
        { echo "Existing system service belongs to another account" >&2; exit 1; }
    else
      grep -Fxq "ConditionUser=$account" "$unit_path" ||
        { echo "Existing user service belongs to another account" >&2; exit 1; }
    fi
  fi
done

# Explicit backend preparation preserves the minimal installer by default.
packages=() groups=() units=() targets=()
manager=none
if [[ "$backends" != none ]]; then
  [[ "$backends" == all ]] && backends=podman,docker,virtualization,incus,samba,nfs
  [[ "$backends" =~ ^[a-z]+(,[a-z]+)*$ ]] || { echo "Invalid backend list" >&2; exit 2; }
  IFS=, read -r -a targets <<< "$backends"
  distribution=$(sed -n 's/^ID=//p' /etc/os-release | tr -d "\"'" | head -n1)
  case "$distribution" in
    ubuntu|debian) manager=apt; packages+=(dbus-user-session) ;;
    arch) manager=pacman ;;
    *) echo "Guided backend setup supports Ubuntu, Debian and Arch Linux" >&2; exit 1 ;;
  esac
  if [[ "$helper_mode" == install ]]; then packages+=(sudo); fi
  declare -A seen=()
  for backend in "${targets[@]}"; do
    [[ -z "${seen[$backend]+x}" ]] || { echo "Duplicate backend: $backend" >&2; exit 2; }
    seen[$backend]=1
    case "$backend:$manager" in
      podman:apt) packages+=(podman podman-compose uidmap slirp4netns passt netavark aardvark-dns nftables) ;;
      podman:pacman) packages+=(podman podman-compose passt netavark aardvark-dns nftables) ;;
      docker:apt)
        if [[ "$distribution" == ubuntu ]]; then packages+=(docker.io docker-compose-v2)
        else packages+=(docker.io docker-cli docker-compose); fi ;;
      docker:pacman) packages+=(docker docker-compose) ;;
      virtualization:apt) packages+=(qemu-system-x86 qemu-utils libvirt-daemon-system libvirt-daemon-driver-qemu libvirt-clients) ;;
      virtualization:pacman) packages+=(qemu-base libvirt) ;;
      incus:apt) packages+=(incus qemu-utils ovmf qemu-system-modules-spice dnsmasq-base) ;;
      incus:pacman) packages+=(incus cdrtools) ;;
      samba:apt) packages+=(samba wsdd-server) ;;
      samba:pacman) packages+=(samba wsdd) ;;
      nfs:apt) packages+=(nfs-kernel-server) ;;
      nfs:pacman) packages+=(nfs-utils) ;;
      *) echo "Unknown backend: $backend" >&2; exit 2 ;;
    esac
    case "$backend" in
      docker) groups+=(docker); units+=(docker.socket docker.service) ;;
      virtualization) groups+=(libvirt); units+=(libvirtd.socket) ;;
      incus) groups+=(incus-admin); units+=(incus.socket) ;;
    esac
  done
fi

cat <<PLAN
Maestro native Linux installation plan
  Workload user: $account (UID $uid, GID $gid)
  User service: $service (enabled only for $account)
  ExecStart: $installed --config $config --linux-mode serve
  Binary SHA256: $sha
  Helper action: $helper_mode
  Helper SHA256: $helper_sha
  Fixed root helper path: /usr/local/libexec/maestro-admin
  Root policy: /etc/maestro/admin-policy.json (default denies all protected writes)
  Exact sudoers rule: /etc/sudoers.d/maestro
  Enable lingering: $([[ "$user_mode:$upgrade" == 0:0 ]] && echo yes || echo unchanged)
  Migrate existing installer-managed system service for this account: $legacy_service
  Initialize missing private YAML/token: $initialize (config exists: $config_exists)
  Selected backends: $backends
  Native manager: $manager (skip packages: $skip_packages)
  Packages: ${packages[*]}
  Supplementary groups: ${groups[*]}
  Native units to enable/start: ${units[*]}
  Existing config/token and data are preserved. Docker/Incus groups grant broad host control.
  Package installation can start daemons; Arch performs a full system upgrade.
  No repositories, VM pools, Incus networks or share definitions are created.
  Completed package/account changes are not rolled back if a later step fails.
PLAN
if ((dry)); then exit 0; fi
if ((!yes)); then
  read -r -p "Apply this plan? [y/N] " approval || exit 1
  [[ "$approval" == y || "$approval" == Y ]] || { echo "Cancelled"; exit 1; }
fi

if [[ "$manager" != none ]]; then
  export PATH=/usr/sbin:/usr/bin:/sbin:/bin
  if ((!skip_packages)); then
    case "$manager" in
      apt) apt-get update; apt-get install -y --no-install-recommends "${packages[@]}" ;;
      pacman) pacman -Syu --needed --noconfirm "${packages[@]}" ;;
    esac
  else
    for package in "${packages[@]}"; do
      case "$manager" in
        apt) [[ "$(dpkg-query -W -f='${Status}' "$package" 2>/dev/null)" == 'install ok installed' ]] ;;
        pacman) pacman -Q "$package" >/dev/null ;;
      esac || { echo "Required package missing: $package" >&2; exit 1; }
    done
  fi
  for group_name in "${groups[@]}"; do
    getent group "$group_name" >/dev/null || { echo "Missing group: $group_name" >&2; exit 1; }
    usermod -a -G "$group_name" "$account"
  done
fi

# Both minimal and guided installations require a running user manager.
prepare_user_manager || {
  echo "Cannot reach workload user systemd manager; ensure systemd/logind and the user D-Bus session are available (dbus-user-session on Debian/Ubuntu)." >&2
  exit 1
}
if [[ "$manager" != none ]]; then
  user_systemctl start dbus.socket
  [[ -S "/run/user/$uid/bus" ]] || { echo "Workload user D-Bus socket unavailable" >&2; exit 1; }
  for unit in "${units[@]}"; do systemctl enable --now "$unit"; done
fi

if ((initialize && !config_exists)); then
  as_workload "$binary" --config "$config" init-linux-config
  as_workload "$binary" --config "$config" --linux-mode check-config
fi

if ((user_mode)); then
  mkdir -p -- "$(dirname -- "$installed")" "$(dirname -- "$service")"
  install_maestro_service
  echo "Maestro installed for $account at $installed."
  exit 0
fi

# All target directories must be fixed, root-owned and non-writable by others.
safe_directory() {
  local path=$1 owner mode
  [[ -d "$path" && ! -L "$path" ]] || { echo "Unsafe directory $path" >&2; exit 1; }
  owner=$(stat -c %u -- "$path")
  mode=$(stat -c %a -- "$path")
  [[ "$owner" == 0 && "$mode" =~ ^[0-7]{3,4}$ ]] &&
    (( (8#$mode & 022) == 0 )) || { echo "Untrusted directory $path" >&2; exit 1; }
}
for dir in / /usr /usr/local /etc /etc/systemd /etc/systemd/system; do
  safe_directory "$dir"
done
if [[ ! -e /etc/systemd/user && ! -L /etc/systemd/user ]]; then
  install -d -o root -g root -m 0755 /etc/systemd/user
fi
safe_directory /etc/systemd/user
install -d -o root -g root -m 0755 /usr/local/bin /usr/local/libexec
safe_directory /usr/local/bin
safe_directory /usr/local/libexec

installed_helper=/usr/local/libexec/maestro-admin
if ((upgrade)) && [[ "$helper_mode" == install && ! -e "$installed_helper" && ! -L "$installed_helper" ]]; then
  helper_mode=keep
fi

# Only an explicit installation can create authorization. Upgrades may
# replace an installed helper binary while leaving its grants alone.
if [[ "$helper_mode" == install ]] && ((!upgrade)); then
  command -v visudo >/dev/null || { echo "visudo required for helper" >&2; exit 1; }
  install -d -o root -g root -m 0755 /etc/maestro /etc/sudoers.d
  safe_directory /etc/maestro
  safe_directory /etc/sudoers.d
  policy=/etc/maestro/admin-policy.json
  if [[ ! -e "$policy" ]]; then
    staged_policy=$(mktemp /etc/maestro/.maestro-policy.XXXXXX)
    printf '{"version":1,"workload_uid":%s,"system_units":[],"package_writes":false,"samba_password":false,"share_writes":false}\n' "$uid" > "$staged_policy"
    chgrp "$gid" "$staged_policy"
    chmod 0640 "$staged_policy"
    mv -n -- "$staged_policy" "$policy"
  fi
  [[ -f "$policy" && ! -L "$policy" && $(stat -c %u -- "$policy") == 0 ]] ||
    { echo "Root policy is unsafe" >&2; exit 1; }
  policy_mode=$(stat -c %a -- "$policy")
  (( (8#$policy_mode & 037) == 0 )) || { echo "Root policy is writable or exposed to other users" >&2; exit 1; }
  # Nonsecret grants are readable by the workload group, but only root can
  # change them. This replaces the old private helper probe.
  chgrp "$gid" "$policy"
  chmod 0640 "$policy"
  rule=/etc/sudoers.d/maestro
  printf -v expected_rule '%s ALL=(root) NOPASSWD: NOSETENV: /usr/local/libexec/maestro-admin ""' "$account"
  if [[ -e "$rule" || -L "$rule" ]]; then
    [[ -f "$rule" && ! -L "$rule" && $(stat -c %u -- "$rule") == 0 ]] ||
      { echo "Unsafe sudoers path" >&2; exit 1; }
    [[ $(<"$rule") == "$expected_rule" ]] ||
      { echo "Refusing foreign sudoers rule" >&2; exit 1; }
  fi
  staged_rule=$(mktemp /etc/sudoers.d/.maestro-rule.XXXXXX)
  trap 'rm -f -- "$staged_rule" "$staged_rule.previous"' EXIT
  printf '%s\n' "$expected_rule" > "$staged_rule"
  chmod 0440 "$staged_rule"
  visudo -cf "$staged_rule" >/dev/null
fi

if [[ "$helper_mode" == install ]]; then
  helper_stage=$(mktemp -d /usr/local/libexec/.maestro-admin.XXXXXX)
  trap 'rm -rf -- "$helper_stage"; if [[ -n ${staged_rule:-} ]]; then rm -f -- "$staged_rule" "$staged_rule.previous"; fi' EXIT
  staged_helper=$helper_stage/next
  if [[ -e "$installed_helper" || -L "$installed_helper" ]]; then
    [[ -f "$installed_helper" && ! -L "$installed_helper" && $(stat -c %u -- "$installed_helper") == 0 ]] ||
      { echo "Unsafe existing helper" >&2; exit 1; }
  fi
  install -o root -g root -m 0755 -- "$helper" "$staged_helper"
fi

install_maestro_service
if [[ "$helper_mode" == install ]]; then
  echo "Maestro helper installed."
elif [[ "$helper_mode" == remove ]]; then
  if [[ -e /etc/sudoers.d/maestro ]]; then
    [[ -f /etc/sudoers.d/maestro && ! -L /etc/sudoers.d/maestro ]] || exit 1
    rm -f -- /etc/sudoers.d/maestro
  fi
  if [[ -e /usr/local/libexec/maestro-admin ]]; then
    [[ -f /usr/local/libexec/maestro-admin && ! -L /usr/local/libexec/maestro-admin ]] || exit 1
    rm -f -- /usr/local/libexec/maestro-admin
  fi
  echo "Helper executable and sudo authorization removed; private policy retained."
fi
echo "Maestro system installation ready for $account."
echo "Manage as $account: systemctl --user status maestro.service"
echo "Complete disposable guest acceptance before production use."
