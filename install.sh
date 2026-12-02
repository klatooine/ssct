#!/usr/bin/env bash
# Install ssct's dependencies, build it, and install it for the current user.
#
#   ./install.sh               install deps (asks before using sudo), build, install to ~/.local,
#                              and enable the ssct systemd user service so it starts at login
#   ./install.sh --yes         don't ask
#   ./install.sh --no-deps     skip the package manager, only check and build
#   ./install.sh --deps-only   install dependencies and stop
#   ./install.sh --no-service  install, but don't enable or start the service
#   ./install.sh --uninstall   stop and disable the service, then remove ssct
#   PREFIX=/opt/ssct ./install.sh
set -euo pipefail
cd "$(dirname "$0")"

PREFIX="${PREFIX:-$HOME/.local}"
MIN_RUST=1.92          # highest rust-version in Cargo.lock (gtk4-rs 0.11)
MIN_GTK=4.10
MIN_ADW=1.6
MIN_HSC=3.0            # first headsetcontrol with `-o json`
HSC_TAG=4.3.0          # built from source where the distro has no package

yes=0 deps=1 build=1 service=1 uninstall=0
for arg in "$@"; do
  case "$arg" in
    -y|--yes) yes=1 ;;
    --no-deps) deps=0 ;;
    --deps-only) build=0 ;;
    --no-service) service=0 ;;
    --uninstall) uninstall=1 ;;
    -h|--help) sed -n '2,/^[^#]/p' "$0" | sed -n 's/^# \{0,1\}//p'; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

say()  { printf '\033[1m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[33mwarning:\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
# version_ge A B: true if version A >= B
version_ge() { [ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1)" = "$2" ]; }

if [ "$(id -u)" -eq 0 ]; then SUDO=(); else SUDO=(sudo); fi

# systemd only looks for user units in ~/.local/share/systemd/user (not ~/.local/lib).
if [ "$PREFIX" = "$HOME/.local" ]; then UNITDIR="$PREFIX/share/systemd/user"; else UNITDIR="$PREFIX/lib/systemd/user"; fi

# True if there's a systemd user manager we can talk to (not the case as root in a container, over plain ssh, ...).
user_systemd() { have systemctl && systemctl --user show-environment >/dev/null 2>&1; }

refresh_caches() {
  for c in gtk4-update-icon-cache gtk-update-icon-cache; do
    have "$c" && { "$c" -qtf "$PREFIX/share/icons/hicolor" 2>/dev/null || true; break; }
  done
  if have update-desktop-database; then update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null || true; fi
}

# ---------------------------------------------------------------- uninstall
if [ "$uninstall" -eq 1 ]; then
  if user_systemd; then
    say "Stopping and disabling ssct.service"
    systemctl --user disable --now ssct.service 2>/dev/null || true
  fi
  say "Removing ssct from $PREFIX"
  make uninstall PREFIX="$PREFIX" UNITDIR="$UNITDIR"
  if user_systemd; then systemctl --user daemon-reload || true; fi
  refresh_caches
  say "ssct is uninstalled. Your settings are still in ~/.config/ssct; delete that folder to remove them."
  exit 0
fi

rust_ok() {
  have cargo && have rustc || return 1
  local v; v="$(rustc --version 2>/dev/null | cut -d' ' -f2 | cut -d- -f1)" || return 1
  version_ge "$v" "$MIN_RUST"
}

# ---------------------------------------------------------------- dependencies
install_deps() {
  local pm pkgs=() rust_pkgs=() hsc_build=() refresh=() install=()
  if   have pacman;  then pm=pacman
  elif have apt-get; then pm=apt
  elif have dnf;     then pm=dnf
  elif have zypper;  then pm=zypper
  else
    warn "no supported package manager (pacman, apt, dnf, zypper). Install these yourself:"
    warn "  a C compiler, make, pkg-config, Rust >= $MIN_RUST, GTK >= $MIN_GTK and libadwaita >= $MIN_ADW"
    warn "  (with development headers), pactl, and headsetcontrol >= $MIN_HSC"
    return 0
  fi

  case "$pm" in
    pacman)
      pkgs=(gcc make pkgconf gtk4 libadwaita libpulse headsetcontrol)
      hsc_build=(cmake git hidapi)
      rust_pkgs=(rust)
      install=("${SUDO[@]}" pacman -S --needed --noconfirm) ;;
    apt)
      pkgs=(ca-certificates curl build-essential pkg-config libgtk-4-dev libadwaita-1-dev pulseaudio-utils headsetcontrol)
      rust_pkgs=()     # Debian/Ubuntu Rust is too old; rustup is used instead
      hsc_build=(cmake git g++ libhidapi-dev)
      refresh=("${SUDO[@]}" apt-get update)
      install=("${SUDO[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends) ;;
    dnf)
      pkgs=(gcc make pkgconf-pkg-config gtk4-devel libadwaita-devel pulseaudio-utils headsetcontrol)
      rust_pkgs=(cargo rust)
      hsc_build=(cmake git gcc-c++ hidapi-devel)
      install=("${SUDO[@]}" dnf install -y) ;;
    zypper)
      pkgs=(gcc make pkg-config gtk4-devel libadwaita-devel pulseaudio-utils headsetcontrol)
      rust_pkgs=(cargo rust)
      hsc_build=(cmake git gcc-c++ libhidapi-devel)
      install=("${SUDO[@]}" zypper --non-interactive install --no-recommends) ;;
  esac
  # Keep an existing (e.g. rustup) toolchain if it is new enough.
  rust_ok || pkgs+=("${rust_pkgs[@]}")

  say "Packages to install with $pm: ${pkgs[*]}"
  say "(HeadsetControl is built from source if $pm has no package for it.)"
  if [ ${#SUDO[@]} -gt 0 ] && [ "$yes" -eq 0 ]; then
    read -r -p "Run this with sudo? [Y/n] " reply
    case "$reply" in [nN]*) warn "skipping package install"; return 0 ;; esac
  fi
  [ ${#SUDO[@]} -eq 0 ] || have sudo || die "sudo not found; run as root or use --no-deps"

  [ ${#refresh[@]} -eq 0 ] || "${refresh[@]}"
  if ! "${install[@]}" "${pkgs[@]}"; then
    # Some repos (Debian, Ubuntu) have no headsetcontrol; retry without it and build it below.
    warn "install failed; retrying without headsetcontrol"
    local rest=()
    for p in "${pkgs[@]}"; do [ "$p" = headsetcontrol ] || rest+=("$p"); done
    "${install[@]}" "${rest[@]}"
  fi

  if ! have headsetcontrol; then
    say "headsetcontrol isn't packaged here; building HeadsetControl $HSC_TAG from source"
    "${install[@]}" "${hsc_build[@]}"
    build_headsetcontrol
  fi

  rust_ok || install_rustup

  # Let the new headsetcontrol udev rules apply without a reboot.
  if have udevadm && [ -d /run/udev ]; then
    { "${SUDO[@]}" udevadm control --reload-rules && "${SUDO[@]}" udevadm trigger; } 2>/dev/null || true
  fi
}

# The distro's Rust is missing or older than MIN_RUST: get a current one with rustup (no root).
install_rustup() {
  if have rustup; then
    say "Updating the stable Rust toolchain with rustup"
    rustup toolchain install stable --profile minimal
    rustup default stable
  else
    say "Rust >= $MIN_RUST isn't available from your packages; installing it with rustup (https://rustup.rs) to ~/.cargo"
    if [ "$yes" -eq 0 ]; then
      read -r -p "Install rustup? [Y/n] " reply
      case "$reply" in [nN]*) return 0 ;; esac
    fi
    have curl || die "curl is needed to install rustup"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  fi
  # shellcheck source=/dev/null
  [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
  return 0
}

# Build https://github.com/Sapd/HeadsetControl and install it to /usr/local,
# with its udev rules in /etc/udev/rules.d so the headset is usable without root.
build_headsetcontrol() {
  local tmp; tmp="$(mktemp -d)"
  git clone --quiet --depth 1 --branch "$HSC_TAG" https://github.com/Sapd/HeadsetControl "$tmp/src"
  cmake -S "$tmp/src" -B "$tmp/build" -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=OFF \
    -DHEADSETCONTROL_VERSION="$HSC_TAG" -Dudev_rules_dir=/etc/udev/rules.d >/dev/null
  cmake --build "$tmp/build" --parallel "$(nproc 2>/dev/null || echo 2)"
  "${SUDO[@]}" cmake --install "$tmp/build" >/dev/null
  rm -rf "$tmp"
}

# ---------------------------------------------------------------- checks
check_deps() {
  local fail=0
  if ! rust_ok; then
    warn "Rust >= $MIN_RUST is required (found: $(rustc --version 2>/dev/null || echo none))."
    warn "  Get a current toolchain from https://rustup.rs"
    fail=1
  fi
  for c in cc make pkg-config; do have "$c" || { warn "missing build tool: $c"; fail=1; }; done
  if have pkg-config; then
    pkg-config --atleast-version="$MIN_GTK" gtk4 ||
      { warn "GTK >= $MIN_GTK dev files not found (have: $(pkg-config --modversion gtk4 2>/dev/null || echo none))"; fail=1; }
    pkg-config --atleast-version="$MIN_ADW" libadwaita-1 ||
      { warn "libadwaita >= $MIN_ADW dev files not found (have: $(pkg-config --modversion libadwaita-1 2>/dev/null || echo none))"; fail=1; }
  fi
  [ "$fail" -eq 0 ] || die "build dependencies are missing (see above)"

  # Runtime tools: the build works without them, the app does not.
  have pactl || warn "pactl not found: output autoswitch and ChatMix won't work (install pulseaudio-utils / libpulse)"
  if have headsetcontrol; then
    local v; v="$(headsetcontrol --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+(\.[0-9]+)?' | head -n1)" || v=""
    if [ -n "$v" ] && ! version_ge "$v" "$MIN_HSC"; then
      warn "headsetcontrol $v is too old, ssct needs >= $MIN_HSC (https://github.com/Sapd/HeadsetControl)"
    fi
  else
    warn "headsetcontrol not found: ssct can't talk to the headset."
    warn "  Install it from https://github.com/Sapd/HeadsetControl (it also installs the udev rules)."
  fi
}

[ "$deps" -eq 0 ] || install_deps
check_deps
[ "$build" -eq 1 ] || { say "Dependencies are ready."; exit 0; }

# ---------------------------------------------------------------- service
# Enable the systemd user unit so ssct (tray, autoswitch, ChatMix) starts with the graphical session.
enable_service() {
  if ! user_systemd; then
    warn "no systemd user session here, so ssct.service was not enabled."
    warn "  Start ssct from your session instead (Hyprland: exec-once = ssct --background)."
    return 0
  fi
  systemctl --user daemon-reload
  say "Enabling ssct.service"
  # A unit outside systemd's search path (custom PREFIX) has to be linked in first.
  systemctl --user enable ssct.service 2>/dev/null ||
    { systemctl --user link "$UNITDIR/ssct.service" && systemctl --user enable ssct.service; }
  if systemctl --user is-active --quiet graphical-session.target; then
    # restart, not start, so a reinstall runs the new binary
    systemctl --user restart ssct.service
    say "ssct.service is running and will start at every login"
  else
    warn "ssct.service is enabled but graphical-session.target isn't active, so it can't start yet."
    warn "  It starts by itself in sessions that reach that target (GNOME, KDE, Hyprland via uwsm)."
    warn "  Otherwise run 'systemctl --user disable ssct.service' and start ssct from your compositor"
    warn "  (Hyprland: exec-once = ssct --background)."
  fi
}

# ---------------------------------------------------------------- build + install
say "Building and installing to $PREFIX"
make install PREFIX="$PREFIX" UNITDIR="$UNITDIR"

refresh_caches
if [ "$service" -eq 1 ]; then
  enable_service
elif user_systemd; then
  systemctl --user daemon-reload || true
fi

case ":$PATH:" in *":$PREFIX/bin:"*) ;; *) warn "$PREFIX/bin is not in your PATH" ;; esac

cat <<MSG

Installed to $PREFIX.
Open the window:  ssct
Service status:   systemctl --user status ssct.service
Logs:             journalctl --user -u ssct.service
Uninstall:        ./install.sh --uninstall$( [ "$PREFIX" = "$HOME/.local" ] || printf ' (with PREFIX=%s)' "$PREFIX")
MSG
