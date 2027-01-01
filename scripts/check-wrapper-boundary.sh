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
# In mod.rs, `super` is the app itself, except inside a nested module such as `tests`.
if found=$(grep -nE '\bsuper::' src/libtorrent/mod.rs | grep -vE '^[0-9]+:[[:space:]]+use super::\*;'); then
  report "src/libtorrent/mod.rs must not use its parent module:" "$found"
fi
if found=$(find src -path src/libtorrent -prune -o -type f -print | grep -E '\.(c|cc|cpp|cxx|h|hh|hpp|hxx|m|mm)$'); then
  report "C and C++ files belong in src/libtorrent:" "$found"
fi
if found=$(grep -rn 'unsafe_code' src --include='*.rs' | grep -vE '^src/(libtorrent/|core/report/crash_hook\.rs:)'); then
  report "Only src/libtorrent and src/core/report/crash_hook.rs may change the unsafe_code lint:" "$found"
fi
exit "$status"
