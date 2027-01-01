//! rBittorrent, a desktop `BitTorrent` client.
// Without this, Windows opens a console next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod libtorrent;
mod terminal;

use anyhow::{Context, Result};
use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

fn main() -> ExitCode {
    let versions = versions(&libtorrent::libtorrent_version());
    // `args` would panic on a file name that is not valid Unicode.
    if std::env::args_os().skip(1).any(|arg| arg == "--version") {
        println!("{versions}");
        return ExitCode::SUCCESS;
    }
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(arg) if arg == "--terminal" => {
            if let Err(error) = run_terminal(args.next().map(PathBuf::from)) {
                eprintln!("{error:#}");
                return ExitCode::FAILURE;
            }
        }
        _ => app::run(versions),
    }
    ExitCode::SUCCESS
}

/// Runs the app without a window. Downloads go to `folder`, or the system's folder for them.
fn run_terminal(folder: Option<PathBuf>) -> Result<()> {
    let folder = folder
        .or_else(dirs::download_dir)
        .context("We couldn't find your downloads folder. Add one after --terminal")?;
    let database = dirs::data_local_dir()
        .context("We couldn't find the folder for app data")?
        .join("rbittorrent/torrents.db");
    let downloads = open_downloads(&database)?;
    terminal::run(&downloads, &folder, io::stdin().lock(), &mut io::stdout())
}

/// Continues the saved torrents, connected to the internet and the local network.
fn open_downloads(database: &Path) -> Result<core::Downloads> {
    let config = libtorrent::Config {
        listen: "0.0.0.0:6881,[::]:6881".into(),
        dht_nodes:
            "dht.libtorrent.org:25401,router.bittorrent.com:6881,dht.transmissionbt.com:6881".into(),
        use_local_network: true,
        save_interval: Duration::from_secs(10),
    };
    core::Downloads::start(database, &config, |problem| {
        eprintln!("{}", terminal::printable(&problem));
    })
}

/// Names the app and engine versions, for bug reports and `--version`.
fn versions(libtorrent: &str) -> String {
    format!(
        "rBittorrent {} (libtorrent {libtorrent})",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_name_the_app_and_the_engine() {
        let expected = concat!(
            "rBittorrent ",
            env!("CARGO_PKG_VERSION"),
            " (libtorrent 2.0.16.0)"
        );
        assert_eq!(versions("2.0.16.0"), expected);
    }
}
