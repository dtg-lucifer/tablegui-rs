#!/usr/bin/env bash
set -euo pipefail

SYSTEM_INSTALL=0
PURGE_CONFIG=0

for arg in "$@"; do
  case "$arg" in
    --system) SYSTEM_INSTALL=1 ;;
    --purge-config) PURGE_CONFIG=1 ;;
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/uninstall-linux.sh [--system] [--purge-config]

Uninstalls the rstablegui binary, SVG icon, and Freedesktop .desktop launcher.

Options:
  --system        Remove from system-wide paths (/usr/local) instead of ~/.local
  --purge-config  Also remove saved configuration and encrypted vault (~/.config/rstablegui)
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

if [ "$SYSTEM_INSTALL" -eq 1 ]; then
  PREFIX="${PREFIX:-/usr/local}"
  DATA_DIR="${XDG_DATA_SYSTEM:-/usr/local/share}"
else
  PREFIX="${PREFIX:-$HOME/.local}"
  DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
fi

BIN_DIR="$PREFIX/bin"
APP_DIR="$DATA_DIR/applications"
ICON_DIR="$DATA_DIR/icons/hicolor/scalable/apps"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/rstablegui"

rm -f "$BIN_DIR/rstablegui" "$APP_DIR/rstablegui.desktop" "$ICON_DIR/rstablegui.svg"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$DATA_DIR/icons/hicolor" >/dev/null 2>&1 || true

echo "Uninstalled rstablegui from $PREFIX."

if [ "$PURGE_CONFIG" -eq 1 ]; then
  if [ -d "$CONFIG_DIR" ]; then
    rm -rf "$CONFIG_DIR"
    echo "Removed configuration and encrypted vault at $CONFIG_DIR."
  fi
elif [ -d "$CONFIG_DIR" ]; then
  echo "Preserved configuration and encrypted vault at $CONFIG_DIR (pass --purge-config to remove)."
fi
