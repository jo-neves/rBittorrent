#!/usr/bin/env bash
# Sets the package version in Cargo.toml and Cargo.lock. Usage: set-version.sh 1.2.3
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:?usage: set-version.sh <version>}
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "\"$version\" is not a version like 1.2.3" >&2
  exit 1
fi
# perl, because sed -i takes different arguments on macOS and Linux.
VERSION=$version perl -pi -e 's/^version = ".*"/version = "$ENV{VERSION}"/' Cargo.toml
cargo update --workspace --quiet
cargo metadata --locked --no-deps --format-version 1 | grep -q "\"version\":\"$version\""
