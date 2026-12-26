#!/usr/bin/env bash
# Run as the workload user for a personal install, or with sudo for a system install.
set -euo pipefail
umask 077
export PATH=/usr/sbin:/usr/bin:/sbin:/bin

die() { printf '%s\n' "$*" >&2; exit 1; }

account= config= update=0
while (($#)); do
  case "$1" in
    --user|--config)
      (($# >= 2)) || die "Missing value for $1"
      if [[ "$1" == --user ]]; then account=$2; else config=$2; fi
      shift ;;
    --update) update=1 ;;
    --help|-h)
      echo "Usage: bash install-linux-release.sh [--user ACCOUNT] [--config /absolute/maestro.yaml]"
      echo "Run without sudo for a personal install. Run with sudo and --user ACCOUNT for a system install with the helper."
      echo "The installer enables a daily automatic update timer in the selected mode."
      exit 0 ;;
    *) die "Unknown option: $1" ;;
  esac
  shift
done

[[ "$(uname -s):$(uname -m)" == Linux:x86_64 ]] ||
  die "The prebuilt Linux release requires x86-64 Linux."
for program in curl sha256sum flock systemctl; do
  command -v "$program" >/dev/null || die "Required command is missing: $program"
done
if ((EUID == 0)); then
  account=${account:-${SUDO_USER:-}}
else
  account=${account:-$(id -un)}
  [[ "$account" == "$(id -un)" ]] || die "Install as the workload user or use sudo."
fi
[[ "$account" =~ ^[a-z_][a-z0-9_-]{0,31}$ && "$account" != root ]] ||
  die "Select an existing non-root workload account with --user."
home=$(getent passwd "$account" | cut -d: -f6) || die "Workload account not found: $account"
[[ "$home" =~ ^/[A-Za-z0-9_./+-]+$ ]] || die "The workload account needs a safe absolute home directory."
config=${config:-$home/.config/maestro/maestro.yaml}
[[ "$config" =~ ^/[A-Za-z0-9_./+-]+\.ya?ml$ && "$config" != *"/../"* ]] ||
  die "The config must be an absolute YAML path."

installer_args=(--user "$account" --config "$config" --skip-packages --yes)
manager=(systemctl)
if ((EUID == 0)); then
  installed=/usr/local/bin/maestro
  updater_dir=/usr/local/libexec
  units_dir=/etc/systemd/system
  lock_dir=/etc/maestro
  workload=(runuser -u "$account" --)
  if ((!update)) && ! command -v visudo >/dev/null; then die "The system install requires sudo and visudo."; fi
else
  installed="$home/.local/bin/maestro"
  updater_dir="$home/.local/libexec"
  units_dir="${XDG_CONFIG_HOME:-$home/.config}/systemd/user"
  lock_dir=$updater_dir
  workload=()
  [[ "$units_dir" =~ ^/[A-Za-z0-9_./+-]+$ ]] || die "Invalid user systemd unit directory."
  manager+=(--user)
  installer_args+=(--user-mode)
fi
updater=$updater_dir/maestro-update
service=$units_dir/maestro-update.service
timer=$units_dir/maestro-update.timer
mkdir -p -- "$lock_dir"
[[ ! -L "$lock_dir" && $(stat -c %u -- "$lock_dir") == "$EUID" ]] ||
  die "Unsafe update lock directory: $lock_dir"
if ((EUID == 0)); then
  lock_mode=$(stat -c %a -- "$lock_dir")
  (( (8#$lock_mode & 022) == 0 )) || die "Unsafe update lock directory permissions."
fi
exec 9< "$lock_dir"
flock -n 9 || die "Another Maestro install or update is running."
completed_version=$lock_dir/maestro-release-version
pending_restart=$lock_dir/maestro-release-pending-restart

repository=https://github.com/vm75/maestro/releases
stable='(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)'
download=(curl -q --proto '=https' --proto-redir '=https' --fail --silent --show-error
  --location --connect-timeout 15 --max-time 180 --retry 2)
latest=$("${download[@]}" --output /dev/null --write-out '%{url_effective}' "$repository/latest")
tag=${latest#"$repository/tag/"}
[[ "$tag" =~ ^v$stable$ ]] || die "GitHub did not return a stable Maestro release tag."

if [[ -e "$installed" || -L "$installed" ]]; then
  [[ -f "$installed" && ! -L "$installed" && $(stat -c %u -- "$installed") == "$EUID" ]] ||
    die "Unsafe or unmanaged Maestro binary: $installed"
  current=$("${workload[@]}" "$installed" --version)
  [[ "$current" =~ ^maestro\ ($stable)$ ]] || die "Installed Maestro is not a stable release."
  current=${current#maestro }
  if [[ "$current" != "${tag#v}" ]]; then
    newest=$(printf '%s\n' "$current" "${tag#v}" | LC_ALL=C sort -V | tail -n 1)
    [[ "$newest" == "${tag#v}" ]] || die "Installed Maestro $current is newer than $tag."
  elif ((update)) && [[ ! -e "$pending_restart" && ! -L "$pending_restart" && -f "$completed_version" && ! -L "$completed_version" && $(<"$completed_version") == "$tag" ]]; then
    echo "Maestro $current is up to date."
    exit 0
  fi
elif ((update)); then
  die "The Maestro binary is missing. Run the release installer again."
fi

bundle=$(mktemp -d /tmp/maestro-release.XXXXXX)
trap 'rm -rf -- "$bundle"' EXIT
# In system mode the installer validates the executable as the workload user.
if ((EUID == 0)); then chmod 0711 "$bundle"; fi
fetch() {
  local asset=$1 checksum name extra
  "${download[@]}" -o "$bundle/$asset" "$repository/download/$tag/$asset"
  "${download[@]}" -o "$bundle/$asset.sha256" "$repository/download/$tag/$asset.sha256"
  read -r checksum name extra < "$bundle/$asset.sha256"
  [[ "$checksum" =~ ^[a-f0-9]{64}$ && "$name" == "$asset" && -z "$extra" ]] ||
    die "Invalid checksum for $asset"
  [[ $(sha256sum -- "$bundle/$asset" | cut -d' ' -f1) == "$checksum" ]] ||
    die "Checksum mismatch for $asset"
}

daemon=maestro-x86_64-unknown-linux-musl-linux-ui
local_installer=maestro-install-linux-local.sh
fetch "$daemon"
fetch "$local_installer"
chmod 0755 "$bundle/$daemon"
[[ $("${workload[@]}" "$bundle/$daemon" --version) == "maestro ${tag#v}" ]] ||
  die "The downloaded Maestro version does not match $tag."
installer_args+=(--binary "$bundle/$daemon")
if ((EUID == 0)) && { ((!update)) || [[ -e "$updater_dir/maestro-admin" || -L "$updater_dir/maestro-admin" ]]; }; then
  helper=maestro-admin-x86_64-unknown-linux-musl
  fetch "$helper"
  installer_args+=(--helper "$bundle/$helper")
fi
if ((update)); then
  installer_args+=(--upgrade)
  if [[ -e "$pending_restart" || -L "$pending_restart" ]]; then
    [[ -f "$pending_restart" && ! -L "$pending_restart" ]] || die "Unsafe pending restart record."
    restart=$(<"$pending_restart")
    [[ "$restart" == yes || "$restart" == no ]] || die "Invalid pending restart record."
  else
    workload_uid=$(id -u "$account")
    runtime=/run/user/$workload_uid
    active_state=$("${workload[@]}" env XDG_RUNTIME_DIR="$runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" \
      systemctl --user show -p ActiveState --value maestro.service)
    case "$active_state" in
      active|activating|reloading|refreshing) restart=yes ;;
      inactive|failed|deactivating) restart=no ;;
      *) die "Cannot determine the current Maestro service state." ;;
    esac
    restart_stage=$(mktemp "$lock_dir/.maestro-release-restart.XXXXXX")
    printf '%s\n' "$restart" > "$restart_stage"
    mv -fT -- "$restart_stage" "$pending_restart"
    sync -f "$lock_dir"
  fi
  if [[ "$restart" == yes ]]; then installer_args+=(--restart-on-upgrade); fi
else
  installer_args+=(--initialize-config)
fi
if ((!update)); then
  mkdir -p -- "$updater_dir" "$units_dir"
  if ((EUID == 0)); then
    for directory in /usr/local "$updater_dir" /etc/systemd "$units_dir"; do
      [[ ! -L "$directory" && $(stat -c %u -- "$directory") == 0 ]] ||
        die "Unsafe system update directory: $directory"
      mode=$(stat -c %a -- "$directory")
      (( (8#$mode & 022) == 0 )) || die "Unsafe system update directory permissions: $directory"
    done
  fi
  check_destination() {
    local destination=$1
    if [[ -e "$destination" || -L "$destination" ]]; then
      [[ -f "$destination" && ! -L "$destination" && $(stat -c %u -- "$destination") == "$EUID" ]] ||
        die "Unsafe update path: $destination"
      if [[ "$destination" != "$updater" ]]; then
        grep -Fxq '# Managed by Maestro release installer' "$destination" ||
          die "Refusing to replace another unit: $destination"
      fi
    fi
  }
  for destination in "$updater" "$service" "$timer"; do
    check_destination "$destination"
    if [[ -f "$destination" ]]; then cp -p -- "$destination" "$bundle/${destination##*/}.previous"; fi
  done
  timer_enabled=0
  if "${manager[@]}" is-enabled --quiet maestro-update.timer; then timer_enabled=1; fi
  timer_active=0
  if "${manager[@]}" is-active --quiet maestro-update.timer; then timer_active=1; fi
  rollback_updater() {
    local status=$? destination previous
    if ((status)); then
      if ((!timer_active)); then "${manager[@]}" stop maestro-update.timer || true; fi
      if ((!timer_enabled)); then "${manager[@]}" disable maestro-update.timer || true; fi
      for destination in "$updater" "$service" "$timer"; do
        previous="$bundle/${destination##*/}.previous"
        if [[ -f "$previous" ]]; then
          publish "$previous" "$destination" "$(stat -c %a -- "$previous")" || true
        else
          rm -f -- "$destination"
        fi
      done
      "${manager[@]}" daemon-reload || true
    fi
    rm -rf -- "$bundle"
  }
  publish() {
    local source=$1 destination=$2 mode=$3 staged
    staged=$(mktemp "${destination}.XXXXXX")
    install -m "$mode" -- "$source" "$staged"
    mv -fT -- "$staged" "$destination"
  }
  updater_environment=
  if ((EUID != 0)); then
    updater_environment="Environment=XDG_CONFIG_HOME=${units_dir%/systemd/user}"
  fi
  cat > "$bundle/update.service" <<UNIT
# Managed by Maestro release installer
[Unit]
Description=Update Maestro on Linux
[Service]
Type=oneshot
$updater_environment
ExecStart=$updater --update --user $account --config $config
UNIT
  cat > "$bundle/update.timer" <<'UNIT'
# Managed by Maestro release installer
[Unit]
Description=Check for stable Maestro updates
[Timer]
OnCalendar=daily
Persistent=true
RandomizedDelaySec=1h
[Install]
WantedBy=timers.target
UNIT
  trap rollback_updater EXIT
  publish "${BASH_SOURCE[0]}" "$updater" 0755
  publish "$bundle/update.service" "$service" 0644
  publish "$bundle/update.timer" "$timer" 0644
  "${manager[@]}" daemon-reload
  "${manager[@]}" enable --now maestro-update.timer
fi
bash "$bundle/$local_installer" "${installer_args[@]}"
trap 'rm -rf -- "$bundle"' EXIT
# Record completion after activation so a later check can retry an interrupted install.
version_stage=$(mktemp "$lock_dir/.maestro-release-version.XXXXXX")
printf '%s\n' "$tag" > "$version_stage"
mv -fT -- "$version_stage" "$completed_version"
rm -f -- "$pending_restart"
echo "Maestro ${tag#v} is installed."
