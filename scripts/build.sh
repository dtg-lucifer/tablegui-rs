#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PROFILE="release"
RUN_TESTS=0

for arg in "$@"; do
  case "$arg" in
    --debug) PROFILE="dev" ;;
    --release) PROFILE="release" ;;
    --dist) PROFILE="dist" ;;
    --test) RUN_TESTS=1 ;;
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/build.sh [--debug|--release|--dist] [--test]

Options:
  --debug     Build dev profile (fast incremental build, opt deps)
  --release   Build optimized release profile (default)
  --dist      Build maximum-LTO dist profile
  --test      Run unit tests before staging artifacts
EOF
      exit 0
      ;;
    *)
      echo "Unknown argument: $arg" >&2
      exit 1
      ;;
  esac
done

# Ensure pkg-config can resolve fontconfig/freetype on multi-distro Linux hosts
# even when PKG_CONFIG_PATH points only to /usr/lib/x86_64-linux-gnu/pkgconfig.
for candidate in /usr/lib/pkgconfig /usr/share/pkgconfig /usr/lib/x86_64-linux-gnu/pkgconfig; do
  if [ -d "$candidate" ]; then
    case ":${PKG_CONFIG_PATH:-}:" in
      *":$candidate:"*) ;;
      *) export PKG_CONFIG_PATH="${PKG_CONFIG_PATH:+$PKG_CONFIG_PATH:}$candidate" ;;
    esac
  fi
done

if [ "$RUN_TESTS" -eq 1 ]; then
  echo "==> Running unit tests..."
  cargo test
fi

case "$PROFILE" in
  dev)
    echo "==> Building debug binary..."
    cargo build
    BIN_PATH="$ROOT_DIR/target/debug/rstablegui"
    ;;
  release)
    echo "==> Building release binary..."
    cargo build --release
    BIN_PATH="$ROOT_DIR/target/release/rstablegui"
    ;;
  dist)
    echo "==> Building dist binary (fat LTO)..."
    cargo build --profile dist
    BIN_PATH="$ROOT_DIR/target/dist/rstablegui"
    ;;
esac

STAGE_DIR="$ROOT_DIR/dist/rstablegui-linux"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/assets" "$STAGE_DIR/packaging/linux" "$STAGE_DIR/scripts"

cp "$BIN_PATH" "$STAGE_DIR/rstablegui"
chmod +x "$STAGE_DIR/rstablegui"
cp "$ROOT_DIR/assets/rstablegui.svg" "$STAGE_DIR/assets/rstablegui.svg"
cp "$ROOT_DIR/packaging/linux/rstablegui.desktop" "$STAGE_DIR/packaging/linux/rstablegui.desktop"
cp "$ROOT_DIR/scripts/install-linux.sh" "$STAGE_DIR/scripts/install-linux.sh"
chmod +x "$STAGE_DIR/scripts/install-linux.sh"
if [ -f "$ROOT_DIR/scripts/uninstall-linux.sh" ]; then
  cp "$ROOT_DIR/scripts/uninstall-linux.sh" "$STAGE_DIR/scripts/uninstall-linux.sh"
  chmod +x "$STAGE_DIR/scripts/uninstall-linux.sh"
fi
[ -f "$ROOT_DIR/FEATURES.md" ] && cp "$ROOT_DIR/FEATURES.md" "$STAGE_DIR/FEATURES.md"

echo "==> Staged artifacts in: $STAGE_DIR"
ls -lh "$STAGE_DIR/rstablegui"
