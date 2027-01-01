#!/usr/bin/env bash
set -euo pipefail

REPO="${RSTABLEGUI_REPO:-dtg-lucifer/tablegui-rs}"
VERSION="latest"
PASS_ARGS=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      if [ "$#" -lt 2 ]; then
        echo "Error: --version requires a release tag (e.g. --version Latest-v0.4.0)." >&2
        exit 1
      fi
      VERSION="$2"
      shift 2
      ;;
    --system)
      PASS_ARGS+=("$1")
      shift
      ;;
    -h|--help)
      cat <<'EOF'
Usage: install.sh [--system] [--version <tag>]

Downloads the latest prebuilt rstablegui Linux release archive from GitHub,
extracts it, and installs the binary, SVG icon, and .desktop launcher.

Options:
  --system          Install system-wide into /usr/local (requires root/sudo)
  --version <tag>   Install a specific GitHub release tag (default: latest)
  -h, --help        Show this help message

Environment:
  RSTABLEGUI_REPO   Override GitHub repo (default: dtg-lucifer/tablegui-rs)
  PREFIX            Override install prefix (default: ~/.local or /usr/local)
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Run with --help for usage." >&2
      exit 1
      ;;
  esac
done

OS="$(uname -s)"
ARCH="$(uname -m)"

if [ "$OS" != "Linux" ]; then
  echo "Error: install.sh only supports Linux (detected: $OS)." >&2
  echo "On Windows, use install.bat instead." >&2
  exit 1
fi

case "$ARCH" in
  x86_64|amd64)
    ASSET="rstablegui-linux-x86_64.tar.gz"
    ;;
  *)
    echo "Error: Unsupported architecture '$ARCH'. Prebuilt binaries are currently published for x86_64." >&2
    exit 1
    ;;
esac

for cmd in curl tar; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "Error: Required command '$cmd' is not installed." >&2
    exit 1
  fi
done

if [ "$VERSION" = "latest" ]; then
  DOWNLOAD_URL="https://github.com/$REPO/releases/latest/download/$ASSET"
else
  DOWNLOAD_URL="https://github.com/$REPO/releases/download/$VERSION/$ASSET"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

ARCHIVE_PATH="$TMP_DIR/$ASSET"

echo "==> Downloading $ASSET ($VERSION) from $REPO..."
curl -fSL --progress-bar "$DOWNLOAD_URL" -o "$ARCHIVE_PATH"

echo "==> Extracting archive..."
tar -xzf "$ARCHIVE_PATH" -C "$TMP_DIR"

BUNDLE_DIR="$TMP_DIR/rstablegui-linux"
INSTALLER="$BUNDLE_DIR/scripts/install-linux.sh"

if [ ! -f "$INSTALLER" ]; then
  echo "Error: Expected installer script not found in archive at $INSTALLER" >&2
  exit 1
fi

chmod +x "$INSTALLER" "$BUNDLE_DIR/rstablegui"

echo "==> Installing rstablegui..."
if [ "${#PASS_ARGS[@]}" -gt 0 ]; then
  "$INSTALLER" --no-build "${PASS_ARGS[@]}"
else
  "$INSTALLER" --no-build
fi
