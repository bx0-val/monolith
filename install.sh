#!/bin/sh
# Monolith — One-line macOS & Linux Installer
# Default (with HTTPS browser takeover):
#   curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo sh
# Block-only mode (no local Root CA installed):
#   curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo MONOLITH_NO_CA=1 sh

set -eu

OS="$(uname -s)"
ARCH="$(uname -m)"
NO_CA="${MONOLITH_NO_CA:-0}"

for arg in "$@"; do
  if [ "$arg" = "--no-ca" ]; then
    NO_CA="1"
  fi
done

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

echo ""
echo "Monolith will install:"
echo "  - Hardened background system service (launchd on macOS / systemd on Linux)"
echo "  - OS firewall rules (PF on macOS / nftables on Linux) + /etc/hosts entries"
if [ "$NO_CA" = "1" ]; then
  echo "  - Mode: --no-ca (block-only, no Root CA installed; solve at http://127.0.0.1:47391)"
else
  echo "  - Local per-machine Root CA (Monolith Local CA) for HTTPS browser tab takeover"
fi
echo "  - Full security details & recovery: https://github.com/bx0-val/monolith/blob/main/SECURITY.md"
echo ""

URL="https://github.com/bx0-val/monolith/releases/latest/download/${ASSET}"
TMP="/tmp/monolith-installer"

echo "Downloading Monolith (${ASSET})..."
curl -fSL "$URL" -o "$TMP"
chmod +x "$TMP"

echo "Installing Monolith system-wide focus guard..."
if [ "$NO_CA" = "1" ]; then
  "$TMP" install --no-ca
else
  "$TMP" install
fi
rm -f "$TMP"

echo ""
echo "Monolith is active."
if [ "$NO_CA" = "1" ]; then
  echo "Open http://127.0.0.1:47391 to solve puzzles or manage sites."
else
  echo "Open any blocked site (e.g. https://instagram.com, https://x.com) or http://127.0.0.1:47391."
fi
