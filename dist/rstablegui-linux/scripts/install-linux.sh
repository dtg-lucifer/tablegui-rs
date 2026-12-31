#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SYSTEM_INSTALL=0
UNINSTALL=0
BUILD_IF_MISSING=1

for arg in "$@"; do
  case "$arg" in
    --system) SYSTEM_INSTALL=1 ;;
    --uninstall) UNINSTALL=1 ;;
    --no-build) BUILD_IF_MISSING=0 ;;
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/install-linux.sh [--system] [--no-build] [--uninstall]

Installs rstablegui binary, SVG icon, and Freedesktop .desktop launcher.
Defaults to user-local XDG paths (~/.local/bin, ~/.local/share/applications).
Use --system with sudo/root to install into /usr/local.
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

if [ "$UNINSTALL" -eq 1 ]; then
  rm -f "$BIN_DIR/rstablegui" "$APP_DIR/rstablegui.desktop" "$ICON_DIR/rstablegui.svg"
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
  command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$DATA_DIR/icons/hicolor" >/dev/null 2>&1 || true
  echo "Uninstalled rstablegui from $PREFIX."
  exit 0
fi

# Locate prebuilt binary or compile via scripts/build.sh
BIN_SRC=""
for candidate in \
  "$ROOT_DIR/rstablegui" \
  "$ROOT_DIR/dist/rstablegui-linux/rstablegui" \
  "$ROOT_DIR/target/dist/rstablegui" \
  "$ROOT_DIR/target/release/rstablegui"; do
  if [ -x "$candidate" ]; then
    BIN_SRC="$candidate"
    break
  fi
done

if [ -z "$BIN_SRC" ]; then
  if [ "$BUILD_IF_MISSING" -eq 1 ] && [ -x "$ROOT_DIR/scripts/build.sh" ]; then
    "$ROOT_DIR/scripts/build.sh" --release
    BIN_SRC="$ROOT_DIR/target/release/rstablegui"
  else
    echo "Error: rstablegui binary not found. Run ./scripts/build.sh first." >&2
    exit 1
  fi
fi

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"

install -m 0755 "$BIN_SRC" "$BIN_DIR/rstablegui"
install -m 0644 "$ROOT_DIR/assets/rstablegui.svg" "$ICON_DIR/rstablegui.svg"

# Substitute Exec= with full binary path so desktop launchers work even when ~/.local/bin isn't in GUI PATH.
sed "s|^Exec=.*|Exec=$BIN_DIR/rstablegui|" \
  "$ROOT_DIR/packaging/linux/rstablegui.desktop" > "$APP_DIR/rstablegui.desktop"
chmod 0644 "$APP_DIR/rstablegui.desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$DATA_DIR/icons/hicolor" >/dev/null 2>&1 || true

echo "Installed rstablegui successfully:"
echo "  Binary:   $BIN_DIR/rstablegui"
echo "  Desktop:  $APP_DIR/rstablegui.desktop"
echo "  Icon:     $ICON_DIR/rstablegui.svg"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo ""
    echo "Note: $BIN_DIR is not currently in PATH; add:"
    echo "  export PATH=\"$BIN_DIR:\$PATH\""
    ;;
esac
