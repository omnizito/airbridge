#!/usr/bin/env bash
set -euo pipefail

# AirBridge clean uninstaller.
# Removes installed binaries, desktop files, Dolphin menu, Polkit policy, and systemd unit.
# Leaves user config (~/.config/airbridge) and downloaded files (~/Downloads/AirBridge) intact
# unless --purge-config is passed.

PURGE_CONFIG=0
for arg in "$@"; do
  case "$arg" in
    --purge-config) PURGE_CONFIG=1 ;;
    -h|--help)
      echo "Usage: $0 [--purge-config]"
      exit 0
      ;;
  esac
done

echo "==> Stopping AirBridge background service if active..."
if command -v systemctl >/dev/null 2>&1; then
  systemctl --user disable --now airbridge.service >/dev/null 2>&1 || true
fi

echo "==> Removing user-local files (if present)..."
rm -f \
  "${HOME}/.local/bin/airbridge" \
  "${HOME}/.local/bin/airbridge-cli" \
  "${HOME}/.local/bin/airbridge-helper" \
  "${HOME}/.local/share/applications/airbridge.desktop" \
  "${HOME}/.local/share/kio/servicemenus/airbridge-send.desktop" \
  "${HOME}/.local/share/icons/hicolor/scalable/apps/airbridge.svg" \
  "${HOME}/.config/systemd/user/airbridge.service" \
  "${HOME}/.config/autostart/airbridge.desktop"

if [[ -e /usr/bin/airbridge || -e /usr/lib/airbridge/airbridge-helper ]]; then
  echo "==> Removing system-installed AirBridge files..."
  read -r -p "Remove /usr/bin/airbridge*, /usr/lib/airbridge, Polkit policy, and desktop entries? [y/N] " confirm
  if [[ "${confirm}" =~ ^[Yy]$ ]]; then
    ELEVATE="sudo"
    if ! command -v sudo >/dev/null 2>&1 && command -v pkexec >/dev/null 2>&1; then
      ELEVATE="pkexec"
    fi
    "${ELEVATE}" rm -rf \
      /usr/bin/airbridge \
      /usr/bin/airbridge-cli \
      /usr/lib/airbridge \
      /usr/share/polkit-1/actions/org.airbridge.helper.policy \
      /usr/share/applications/airbridge.desktop \
      /usr/share/kio/servicemenus/airbridge-send.desktop \
      /usr/share/icons/hicolor/scalable/apps/airbridge.svg \
      /usr/lib/systemd/user/airbridge.service
  fi
fi

if [[ "${PURGE_CONFIG}" -eq 1 ]]; then
  rm -rf "${HOME}/.config/airbridge" "${HOME}/.local/share/airbridge"
  echo "Removed ~/.config/airbridge and ~/.local/share/airbridge."
fi

if command -v kbuildsycoca6 >/dev/null 2>&1; then
  kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
fi
if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
fi

echo "AirBridge uninstalled cleanly. Your received files in ~/Downloads/AirBridge were preserved."
