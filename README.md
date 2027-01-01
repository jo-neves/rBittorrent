# rBittorrent

A desktop BitTorrent client for Linux, Windows and macOS, written in Rust with [GPUI](https://www.gpui.rs). The goal is to play videos and music while they download.

**Status:** early development. You can download and manage torrents. Playing them while they download comes later.

## Install

Get the latest installer from [Releases](https://github.com/jo-neves/rBittorrent/releases):

| System | File |
|---|---|
| Linux (x64, glibc 2.39 or later) | `.deb`, or `.AppImage` for other distributions |
| macOS 15 or later (Apple Silicon) | `.dmg` |
| Windows (x64) | `.exe` |

The installers aren't signed yet, so your system may warn you when you open them. `SHA256SUMS` in each release lets you check your download.

## Use

Select **Add torrent**, then paste a magnet link or choose a `.torrent` file. You can pick files, priorities, a folder, a category and tags before the download starts. A magnet link doesn't include its file list, so choose its files in the **Content** tab once a peer has sent them.

Select a torrent to see its details:

| Tab | What it shows |
|---|---|
| Info | Size, progress, ratio, save folder, hash, category and tags |
| Content | Files and folders, which to download, and their priority |
| Settings | This torrent's category and tags |
| Trackers | Whether each tracker works, and why not |
| Peers | Everyone you're connected to, live |
| Speed | Download and upload speed over the last 5 minutes |
| Log | What happened since you opened the app |

A torrent has at most one category and any number of tags. Create them in the sidebar, and select one to see only its torrents. Deleting one never removes a torrent.

Settings has the download folder and the theme: Light, Dark, Grey (a softer dark), or System, which follows your system as it changes.

Torrents continue where they stopped the next time you open the app. Progress is saved every 10 seconds, so a crash costs little.

Private torrents only use their own trackers. Add them from a `.torrent` file: a magnet link doesn't say that its torrent is private, so rBittorrent looks for it in the public DHT until the details arrive.

### Where your data is

Everything except your downloads is in the `rbittorrent` folder, in `~/.local/share` on Linux, `~/Library/Application Support` on macOS and `%LOCALAPPDATA%` on Windows:

- `torrents.db` has your torrents, their progress, and your settings.
- `logs/` has the app's log: what it did and which errors it hit, in at most two files of 1 MB.
- `crashes/` has a report for each of the last 10 crashes, including crashes inside libtorrent.

### Report a problem

Open **Settings**, then select **View report**. Check the text, copy it, and paste it into a [GitHub issue](https://github.com/jo-neves/rBittorrent/issues). **Save report** keeps the whole log in a file instead.

If rBittorrent crashed or didn't close properly, it offers the same report the next time you open it. rBittorrent never sends anything by itself.

Issues are public, so the log and crash reports leave out the names of torrents and files, links, hashes, trackers, network addresses, and folders. Torrents appear as numbers.

## Use from a terminal

```sh
rbittorrent --terminal ~/Downloads
```

Without a folder, downloads go to your system's downloads folder. Then type commands:

| Command | What it does |
|---|---|
| `add <magnet link or .torrent file>` | Start a download |
| `list` | Show all torrents |
| `pause <number>`, `resume <number>` | Pause or continue a torrent |
| `remove <number>` | Remove a torrent and keep its files |
| `delete <number>` | Remove a torrent and delete its files |
| `help` | Show these commands |
| `quit` | Save and close |

These are the same torrents as in the window, so close one before you open the other.

On Windows, the installed app has no terminal. Build from source and use `cargo run -- --terminal` instead.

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
| `src/libtorrent/` | Wrapper around the libtorrent C++ library. The only place for C++; it never uses the rest of the app. Besides it, only `src/core/report/crash_hook.rs` may use `unsafe`. |
| `src/core/` | What the app does with torrents, and the SQLite database that remembers them. No interface code. |
| `src/core/report/` | The app's log, crash reports, and the helper process that notices crashes outside Rust |
| `src/app/` | The interface. It never waits for the disk or the network. |
| `src/terminal.rs` | The `--terminal` commands |
| `src/format.rs` | How sizes, speeds and states read, in the window and the terminal |
| `assets/themes.json` | Colours of the themes |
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

### Read a crash report

If libtorrent crashed, each line of the stack trace has an offset in the app, like `rbittorrent+0x1a2b3c`. If Rust code panicked, the report names the line of code that did, and only on Windows does the stack trace have offsets, like `+0x1a2b3c`. To get the line of code for an offset, unpack the release's `debug-files-Linux.tar.gz` and run:

```sh
addr2line -Cfie debug-files/rbittorrent.debug 0x1a2b3c
```

On macOS, use `atos -o <file in rbittorrent.dSYM> -offset 0x1a2b3c`. On Windows, use `llvm-symbolizer --relative-address --obj=rbittorrent.exe 0x1a2b3c` with the `.pdb` next to the app.

## Licence

[AGPL-3.0-or-later](LICENSE)
