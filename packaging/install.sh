#!/usr/bin/env bash
set -euo pipefail

# AirBridge installer for Arch Linux / CachyOS & KDE Plasma.
# Never modifies kernel modules, Wi-Fi drivers, Secure Boot, regulatory domains,
# or permanent NetworkManager configuration.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${ROOT_DIR}/target/release"
MODE="system"

usage() {
  cat <<EOF
Usage: $0 [--user | --system] [--skip-build]

  --system      Install binaries, Polkit policy, desktop entry, icon, KDE Dolphin
                context menu, and optional systemd user unit to /usr (default).
  --user        Install GUI/CLI/Dolphin/icon/service under ~/.local without root
                (note: Polkit still requires /usr/lib/airbridge/airbridge-helper
                or a generic pkexec prompt for AWDL radio access).
  --skip-build  Use existing binaries in target/release/.
EOF
}

SKIP_BUILD=0
if [[ -x "${ROOT_DIR}/bin/airbridge" && ! -f "${ROOT_DIR}/Cargo.toml" ]]; then
  BIN_DIR="${ROOT_DIR}/bin"
  SKIP_BUILD=1
fi
for arg in "$@"; do
  case "$arg" in
    --user) MODE="user" ;;
    --system) MODE="system" ;;
    --skip-build) SKIP_BUILD=1 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $arg"; usage; exit 1 ;;
  esac
done

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "==> Building AirBridge release binaries..."
  export PATH="${HOME}/.cargo/bin:${PATH}"
  (cd "${ROOT_DIR}" && cargo build --release -p airbridge-gui -p airbridge-cli -p airbridge-helper)
fi

for b in airbridge airbridge-cli airbridge-helper; do
  if [[ ! -x "${BIN_DIR}/${b}" ]]; then
    echo "Error: missing built binary ${BIN_DIR}/${b}" >&2
    exit 1
  fi
done

if [[ "${MODE}" == "user" ]]; then
  echo "==> Installing AirBridge into ~/.local..."
  install -Dm755 "${BIN_DIR}/airbridge" "${HOME}/.local/bin/airbridge"
  install -Dm755 "${BIN_DIR}/airbridge-cli" "${HOME}/.local/bin/airbridge-cli"
  install -Dm755 "${BIN_DIR}/airbridge-helper" "${HOME}/.local/bin/airbridge-helper"
  install -Dm644 "${ROOT_DIR}/assets/airbridge.desktop" "${HOME}/.local/share/applications/airbridge.desktop"
  install -Dm755 "${ROOT_DIR}/assets/airbridge-send.desktop" "${HOME}/.local/share/kio/servicemenus/airbridge-send.desktop"
  install -Dm644 "${ROOT_DIR}/assets/icons/airbridge.svg" "${HOME}/.local/share/icons/hicolor/scalable/apps/airbridge.svg"
  install -Dm644 "${ROOT_DIR}/assets/airbridge.service" "${HOME}/.config/systemd/user/airbridge.service"
  sed -i "s|/usr/bin/airbridge|${HOME}/.local/bin/airbridge|g" "${HOME}/.config/systemd/user/airbridge.service"
else
  echo "==> System installation will install:"
  echo "    /usr/bin/airbridge"
  echo "    /usr/bin/airbridge-cli"
  echo "    /usr/lib/airbridge/airbridge-helper"
  echo "    /usr/share/polkit-1/actions/org.airbridge.helper.policy"
  echo "    /usr/share/applications/airbridge.desktop"
  echo "    /usr/share/kio/servicemenus/airbridge-send.desktop"
  echo "    /usr/share/icons/hicolor/scalable/apps/airbridge.svg"
  echo "    /usr/lib/systemd/user/airbridge.service"
  echo ""
  read -r -p "Proceed with system installation (uses pkexec/sudo)? [y/N] " confirm
  if [[ ! "${confirm}" =~ ^[Yy]$ ]]; then
    echo "Installation cancelled."
    exit 0
  fi

  ELEVATE="sudo"
  if ! command -v sudo >/dev/null 2>&1 && command -v pkexec >/dev/null 2>&1; then
    ELEVATE="pkexec"
  fi

  "${ELEVATE}" install -Dm755 "${BIN_DIR}/airbridge" /usr/bin/airbridge
  "${ELEVATE}" install -Dm755 "${BIN_DIR}/airbridge-cli" /usr/bin/airbridge-cli
  "${ELEVATE}" install -Dm755 "${BIN_DIR}/airbridge-helper" /usr/lib/airbridge/airbridge-helper
  "${ELEVATE}" install -Dm644 "${ROOT_DIR}/assets/org.airbridge.helper.policy" /usr/share/polkit-1/actions/org.airbridge.helper.policy
  "${ELEVATE}" install -Dm644 "${ROOT_DIR}/assets/airbridge.desktop" /usr/share/applications/airbridge.desktop
  "${ELEVATE}" install -Dm755 "${ROOT_DIR}/assets/airbridge-send.desktop" /usr/share/kio/servicemenus/airbridge-send.desktop
  "${ELEVATE}" install -Dm644 "${ROOT_DIR}/assets/icons/airbridge.svg" /usr/share/icons/hicolor/scalable/apps/airbridge.svg
  "${ELEVATE}" install -Dm644 "${ROOT_DIR}/assets/airbridge.service" /usr/lib/systemd/user/airbridge.service
fi

if command -v kbuildsycoca6 >/dev/null 2>&1; then
  kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "${HOME}/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi
if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
fi

echo ""
echo "AirBridge installed cleanly."
echo "Optional background service: systemctl --user enable --now airbridge.service"
echo "Run diagnostics anytime:     airbridge-cli doctor"
