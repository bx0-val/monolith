#!/bin/sh
# Monolith — One-line macOS & Linux Installer
# Usage: curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo sh

set -eu

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin)
    case "$ARCH" in
      arm64) ASSET="monolith-macos-arm64" ;;
      x86_64) ASSET="monolith-macos-x86_64" ;;
      *) echo "Unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  Linux)
    case "$ARCH" in
      x86_64|amd64) ASSET="monolith-linux-x86_64" ;;
      *) echo "Unsupported Linux architecture: $ARCH (build from source with cargo build --release)" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $OS" >&2
    exit 1
    ;;
esac

if [ "$(id -u)" -ne 0 ]; then
  echo "Please run with sudo: curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo sh" >&2
  exit 1
fi

URL="https://github.com/bx0-val/monolith/releases/latest/download/${ASSET}"
TMP="/tmp/monolith-installer"

echo "Downloading Monolith (${ASSET})..."
curl -fSL "$URL" -o "$TMP"
chmod +x "$TMP"

echo "Installing Monolith kernel focus guard..."
"$TMP" install
rm -f "$TMP"

echo ""
echo "Monolith is active."
echo "Open https://instagram.com, https://x.com, or http://127.0.0.1:47391."
