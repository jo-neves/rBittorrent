//! rBittorrent, a desktop `BitTorrent` client.
// Without this, Windows opens a console next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod format;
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
    let data = match data_folder() {
        Ok(data) => data,
        Err(error) => {
            eprintln!("{error:#}");
            return ExitCode::FAILURE;
        }
    };
    let crashes = data.join("crashes");
    core::crash::report_panics(crashes.clone(), versions.clone());
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == "--terminal") {
        if let Err(error) = run_terminal(&data, args.next().map(PathBuf::from)) {
            eprintln!("{error:#}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let (inbox, on_news) = app::inbox();
    let downloads = open_downloads(&data, on_news);
    let crash_report = crash_report_to_show(&crashes, &downloads);
    app::run(app::Startup {
        versions,
        downloads,
        inbox,
        crash_report,
    });
    ExitCode::SUCCESS
}

/// Returns where the app keeps everything except downloads.
fn data_folder() -> Result<PathBuf> {
    let folder = dirs::data_local_dir().context("We couldn't find the folder for app data")?;
    Ok(folder.join("rbittorrent"))
}

/// Runs the app without a window. Downloads go to `folder`, or the system's folder for them.
fn run_terminal(data: &Path, folder: Option<PathBuf>) -> Result<()> {
    let folder = folder
        .or_else(dirs::download_dir)
        .context("We couldn't find your downloads folder. Add one after --terminal")?;
    let downloads = open_downloads(data, |news| {
        if let core::News::Problem(problem) = news {
            eprintln!("{}", terminal::printable(&problem));
        }
    })?;
    terminal::run(&downloads, &folder, io::stdin().lock(), &mut io::stdout())
}

/// Continues the saved torrents, connected to the internet and the local network.
fn open_downloads(
    data: &Path,
    on_news: impl Fn(core::News) + Send + Sync + 'static,
) -> Result<core::Downloads> {
    let config = libtorrent::Config {
        listen: "0.0.0.0:6881,[::]:6881".into(),
        dht_nodes:
            "dht.libtorrent.org:25401,router.bittorrent.com:6881,dht.transmissionbt.com:6881".into(),
        use_local_network: true,
        save_interval: Duration::from_secs(10),
    };
    core::Downloads::start(&data.join("torrents.db"), &config, on_news)
}

/// Returns a crash report that the user wasn't told about yet, if the main window can show it.
fn crash_report_to_show(crashes: &Path, downloads: &Result<core::Downloads>) -> Option<PathBuf> {
    // Without the torrents, there is no main window. The report stays new for the next start.
    if downloads.is_err() {
        return None;
    }
    core::crash::take_new_report(crashes).unwrap_or_else(|error| {
        eprintln!("We couldn't check for crash reports: {error:#}");
        None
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
    use crate::core::{Downloads, tests::support::config};
    use tempfile::TempDir;

    #[test]
    fn keeps_a_crash_report_until_the_torrents_open() {
        let root = TempDir::new().unwrap();
        let crashes = root.path().join("crashes");
        std::fs::create_dir(&crashes).unwrap();
        std::fs::write(crashes.join("2027-01-01.new.txt"), "crash").unwrap();
        let start = || Downloads::start(&root.path().join("torrents.db"), &config(), |_| {});

        let open = start();
        let already_running = start();
        assert!(already_running.is_err());
        assert_eq!(crash_report_to_show(&crashes, &already_running), None);

        let report = crash_report_to_show(&crashes, &open).unwrap();
        assert_eq!(std::fs::read_to_string(report).unwrap(), "crash");
    }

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
