//! rBittorrent, a desktop `BitTorrent` client.
// Without this, Windows opens a console next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod format;
mod libtorrent;
mod terminal;

use anyhow::{Context, Result};
use core::{
    Reporter,
    report::crash_helper::{self, CrashWatch},
};
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::Duration,
};

fn main() -> ExitCode {
    let versions = versions(&libtorrent::libtorrent_version());
    // `args` would panic on a file name that is not valid Unicode.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|arg| arg == "--version") {
        println!("{versions}");
        return ExitCode::SUCCESS;
    }
    if let [option, crashes, socket] = &args[..]
        && option == crash_helper::OPTION
    {
        return exit_code(crash_helper::run(crashes, socket, versions));
    }
    let data = match data_folder() {
        Ok(data) => data,
        Err(error) => return exit_code(Err(error)),
    };
    let reporter = Reporter::open(&data, versions);
    reporter.record();
    tracing::info!("Started rBittorrent {}", env!("CARGO_PKG_VERSION"));
    // Until the end, because dropping it stops watching.
    let _watch = watch_for_crashes(&reporter)
        .inspect_err(|error| tracing::error!("Crashes in libtorrent won't be reported: {error:#}"));

    let mut args = args.into_iter();
    if args.next().is_some_and(|arg| arg == "--terminal") {
        let result = run_terminal(&data, args.next().map(PathBuf::from));
        if let Err(error) = &result {
            tracing::error!("{error:#}");
        }
        tracing::info!("Closed");
        reporter.flush();
        return exit_code(result);
    }
    let (inbox, on_news) = app::inbox();
    let downloads = open_downloads(&data, on_news);
    let bad_ending = if downloads.is_ok() {
        reporter.begin().unwrap_or_else(|error| {
            tracing::error!("{error:#}");
            None
        })
    } else {
        // Another copy of the app may be running.
        None
    };
    app::run(app::Startup {
        downloads,
        inbox,
        reporter,
        bad_ending,
    });
    ExitCode::SUCCESS
}

/// Shows an error in the terminal, if there is one.
fn exit_code(result: Result<()>) -> ExitCode {
    let Err(error) = result else {
        return ExitCode::SUCCESS;
    };
    eprintln!("{error:#}");
    ExitCode::FAILURE
}

/// Starts this program again, as the helper that reports crashes outside Rust.
fn watch_for_crashes(reporter: &Reporter) -> Result<CrashWatch> {
    let mut helper = Command::new(std::env::current_exe()?);
    helper.arg(crash_helper::OPTION);
    crash_helper::watch(helper, reporter.crashes())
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
