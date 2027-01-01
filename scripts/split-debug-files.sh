#!/usr/bin/env bash
# Moves the line numbers out of the release build into debug-files/. Together with the offsets in a
# crash report, they say which line of code crashed. The app keeps the names of its functions.
set -euo pipefail
cd "$(dirname "$0")/.."

build=target/release-gui
mkdir -p debug-files
case "$(uname -s)" in
  Linux)
    objcopy --only-keep-debug "$build/rbittorrent" debug-files/rbittorrent.debug
    objcopy --strip-debug --add-gnu-debuglink=debug-files/rbittorrent.debug "$build/rbittorrent"
    ;;
  Darwin)
    # macOS never puts them in the app itself.
    dsymutil "$build/rbittorrent" -o debug-files/rbittorrent.dSYM
    strip -S "$build/rbittorrent"
    ;;
  *)
    # Windows neither.
    cp "$build/rbittorrent.pdb" debug-files/
    ;;
esac
