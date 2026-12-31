#!/usr/bin/env bash
# Fails if the libtorrent wrapper uses app code, or if C++ or unsafe code appears outside it.
set -euo pipefail
cd "$(dirname "$0")/.."

status=0
report() {
  echo "$1" >&2
  echo "$2" >&2
  status=1
}

if found=$(grep -rnE '\b(crate|rbittorrent)::|\bsuper::super\b' src/libtorrent --include='*.rs'); then
  report "src/libtorrent must not use the rest of the app:" "$found"
fi
if found=$(find src -path src/libtorrent -prune -o \( -name '*.c' -o -name '*.cpp' -o -name '*.h' -o -name '*.hpp' \) -print | grep .); then
  report "C and C++ files belong in src/libtorrent:" "$found"
fi
if found=$(grep -rnE 'allow\(.*unsafe_code' src --include='*.rs' | grep -v '^src/libtorrent/'); then
  report "Only src/libtorrent may allow unsafe code:" "$found"
fi
exit "$status"
