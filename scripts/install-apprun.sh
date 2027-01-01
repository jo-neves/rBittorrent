#!/usr/bin/env bash
# Installs the AppImage launcher where cargo-packager looks for it.
#
# cargo-packager 0.11.8 downloads it without execute permission for everyone, and appimagetool then
# refuses to build the AppImage. It keeps a file that is already there. Remove this script once a
# release fixes https://github.com/crabnebula-dev/cargo-packager/issues/533.
set -euo pipefail

sha256=f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f
target="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage/AppRun-x86_64"

mkdir -p "$(dirname "$target")"
curl -fsSL -o "$target" https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64
echo "$sha256  $target" | sha256sum -c
chmod 755 "$target"
