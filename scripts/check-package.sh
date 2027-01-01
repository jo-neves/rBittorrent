#!/usr/bin/env bash
# Installs or unpacks the installers in dist/ and checks the app inside runs and reports its version.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)

check() {
  local output
  output=$("$@" --version)
  echo "$1: $output"
  if [[ "$output" != "rBittorrent $version (libtorrent 2.0."* ]]; then
    echo "expected version $version" >&2
    exit 1
  fi
}

case "$(uname -s)" in
  Linux)
    sudo apt-get install -yq ./dist/*.deb
    check rbittorrent
    chmod +x dist/*.AppImage
    check ./dist/*.AppImage
    ;;
  Darwin)
    mount=$(mktemp -d)
    # The image shows the licence and waits for an answer before it mounts.
    PAGER=cat hdiutil attach -quiet -nobrowse -mountpoint "$mount" dist/*.dmg <<< Y
    trap 'hdiutil detach -quiet "$mount"' EXIT
    check "$mount"/*.app/Contents/MacOS/rbittorrent
    ;;
  *)
    # /S installs silently.
    MSYS_NO_PATHCONV=1 ./dist/*.exe /S
    check "$(find "$LOCALAPPDATA" "$PROGRAMFILES" -maxdepth 3 -iname rbittorrent.exe 2>/dev/null | head -1)"
    ;;
esac
