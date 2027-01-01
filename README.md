# rBittorrent

A desktop BitTorrent client for Linux, Windows and macOS, written in Rust with [GPUI](https://www.gpui.rs). The goal is to play videos and music while they download.

**Status:** early development. You can install and open the app, but it can't download torrents yet.

## Install

Get the latest installer from [Releases](https://github.com/jo-neves/rBittorrent/releases):

| System | File |
|---|---|
| Linux (x64, glibc 2.39 or later) | `.deb`, or `.AppImage` for other distributions |
| macOS 15 or later (Apple Silicon) | `.dmg` |
| Windows (x64) | `.exe` |

The installers aren't signed yet, so your system may warn you when you open them. `SHA256SUMS` in each release lets you check your download.

## Build from source

You need [Rust](https://rustup.rs), a C++17 compiler, pkg-config, and libtorrent 2.0.16 or a later 2.0 release.

On Fedora:

```sh
sudo dnf install gcc-c++ rb_libtorrent-devel openssl-devel boost-devel \
  libxkbcommon-devel libxkbcommon-x11-devel wayland-devel libxcb-devel \
  fontconfig-devel freetype-devel
cargo run
```

On other systems, build libtorrent with [vcpkg](https://vcpkg.io) from this folder, then point pkg-config at it. Use the triplet for your system: `x64-linux-release`, `arm64-osx-release` or `x64-windows-static-md-release`.

```sh
vcpkg install --triplet x64-linux-release --host-triplet x64-linux-release
export PKG_CONFIG_PATH="$PWD/vcpkg_installed/x64-linux-release/lib/pkgconfig"
export PKG_CONFIG_ALL_STATIC=1
cargo run
```

`.github/actions/libtorrent/action.yml` lists the system packages each platform needs.

## Code layout

Everything is one Cargo package.

| Folder | Contents |
|---|---|
| `src/libtorrent/` | Wrapper around the libtorrent C++ library. The only place for C++ and `unsafe`; it never uses the rest of the app. |
| `src/app/` | The interface |
| `vcpkg-ports/` | Recipe that builds libtorrent 2.0 the same way on every system |
| `scripts/` | Checks and release steps used by CI |

## Contributing

Run these before you open a pull request:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo audit
cargo deny check bans licenses sources
deslop-please --lang rust
./scripts/check-wrapper-boundary.sh
```

Every pull request runs the same checks, plus tests and installer builds on all three systems.

### Releases

Every merge to `master` publishes a release. If several land while one is being built, the next release includes them all. `master` only takes squash merges, so the pull request's title becomes the commit that decides the version, following [Conventional Commits](https://www.conventionalcommits.org):

| Title starts with | Version change |
|---|---|
| `feat:` | 0.1.0 to 0.2.0 |
| a breaking change, such as `feat!:` | 0.1.0 to 0.2.0, until 1.0 |
| anything else | 0.1.0 to 0.1.1 |

After a release, merge `master` back into `next`. Squashing gives `master` a new commit, and without this the next release pull request would show conflicts.

## Licence

[AGPL-3.0-or-later](LICENSE)
