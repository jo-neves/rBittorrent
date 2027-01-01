//! The problem report: what the user can paste into a GitHub issue, or attach to one.

mod app_log;
mod crash;
pub mod crash_helper;
mod crash_hook;
mod private;
mod stack_trace;

#[cfg(test)]
pub use app_log::logged;

use anyhow::{Context, Result};
use app_log::AppLog;
use parking_lot::Mutex;
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tracing_subscriber::prelude::*;

/// GitHub allows 65,536 characters. The rest is for the user's own words.
const MAX_ISSUE: usize = 60_000;
/// Leaves room for the log. The start of a crash report says the most.
const MAX_CRASH: usize = 30_000;
/// Longer than any row of backticks in the text, so that the text can't end its block.
const FENCE: &str = "``````";

/// Records what the app does, and turns it into reports. Nothing is ever sent.
pub struct Reporter {
    versions: String,
    crashes: PathBuf,
    logs: PathBuf,
    /// Exists while the app runs. If it is there at the start, the app didn't close properly.
    running: PathBuf,
    /// `None` if the log can't be opened, which must not stop the app.
    log: Option<AppLog>,
    /// How the app crashed last time, once the user was told.
    last_crash: Mutex<Option<String>>,
}

/// How the app ended last time, if not by closing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadEnding {
    /// There is a crash report.
    Crashed,
    /// Something ended the app, such as the system. Nobody could write a report.
    Stopped,
}

/// What the user can check and share.
#[derive(Clone, Debug)]
pub struct Report {
    /// Everything except the log, as Markdown.
    about: String,
    log: String,
}

impl Reporter {
    /// Keeps its files in `data`. `versions` goes into every report.
    pub fn open(data: &Path, versions: String) -> Self {
        let logs = data.join("logs");
        let log = AppLog::open(&logs)
            .inspect_err(|error| eprintln!("{error:#}"))
            .ok();
        Self {
            versions,
            crashes: data.join("crashes"),
            running: data.join("running"),
            logs,
            log,
            last_crash: Mutex::new(None),
        }
    }

    /// Records this process's events and panics from now on.
    pub fn record(&self) {
        if let Some(log) = self.log.clone() {
            // Fails only if something else already records them.
            let _ = tracing_subscriber::registry().with(log).try_init();
        }
        crash::report_panics(
            self.crashes.clone(),
            self.versions.clone(),
            self.log.clone(),
        );
    }

    /// The app and engine versions.
    pub fn versions(&self) -> &str {
        &self.versions
    }

    /// Where crash reports go.
    pub fn crashes(&self) -> &Path {
        &self.crashes
    }

    /// Notes that the app is running, and returns how it ended last time, if that was bad. Call
    /// this only when no other copy of the app can be running.
    pub fn begin(&self) -> Result<Option<BadEnding>> {
        let was_running = self.running.exists();
        File::create(&self.running).context("We couldn't note that the app is running")?;
        let crash = crash::take_new_reports(&self.crashes)?;
        let ending = match (&crash, was_running) {
            (Some(_), _) => Some(BadEnding::Crashed),
            (None, true) => Some(BadEnding::Stopped),
            (None, false) => None,
        };
        if ending == Some(BadEnding::Stopped) {
            tracing::warn!("The app didn't close properly last time");
        }
        *self.last_crash.lock() = crash;
        Ok(ending)
    }

    /// Notes that the app closed properly. Does nothing without `begin`.
    pub fn end(&self) {
        match fs::remove_file(&self.running) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                tracing::error!("We couldn't note that the app closed: {error}");
            }
            _ => tracing::info!("Closed"),
        }
        self.flush();
    }

    /// Waits until the log is written.
    pub fn flush(&self) {
        if let Some(log) = &self.log {
            log.flush();
        }
    }

    /// Reads everything for a report. Waits for the disk.
    pub fn report(&self) -> Result<Report> {
        self.flush();
        // Crashes since the start, or ones that the user wasn't told about yet.
        let new = crash::new_reports(&self.crashes)?;
        let crash = self.last_crash.lock().clone().into_iter().chain(new);
        let crash = crash.collect::<Vec<_>>().join("\n");
        Ok(Report::new(
            &self.versions,
            &os_info::get().to_string(),
            &crash,
            app_log::read(&self.logs)?,
        ))
    }
}

impl Report {
    /// `crash` is empty if there was none.
    fn new(versions: &str, system: &str, crash: &str, log: String) -> Self {
        let mut about = format!("{versions}\n{system} ({})\n", std::env::consts::ARCH);
        if !crash.is_empty() {
            let crash = &crash[..crash.floor_char_boundary(MAX_CRASH)];
            about += &block("Crash", crash);
        }
        Self { about, log }
    }

    /// Returns the report with the whole log.
    pub fn whole(&self) -> String {
        self.with_log(&self.log)
    }

    /// Returns the report without the oldest lines of the log, if it is too long for an issue.
    pub fn for_issue(&self) -> String {
        // Bytes, which are never fewer than characters.
        let room = MAX_ISSUE.saturating_sub(self.with_log("").len());
        if self.log.len() <= room {
            return self.whole();
        }
        // The line that the limit falls in is left out too.
        let newest = &self.log[self.log.ceil_char_boundary(self.log.len() - room)..];
        self.with_log(newest.split_once('\n').map_or("", |(_, lines)| lines))
    }

    fn with_log(&self, log: &str) -> String {
        format!("{}{}", self.about, block("Log", log))
    }
}

/// Shows text as it is, below a heading.
fn block(heading: &str, text: &str) -> String {
    let text = text.trim_end();
    format!("\n### {heading}\n{FENCE}text\n{text}\n{FENCE}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn a_copied_report_fits_an_issue_and_keeps_the_newest_lines() {
        let log = (0..20_000).fold(String::new(), |log, line| {
            log + &format!("line {line} \u{e9}\n")
        });
        let crash = "\u{e9}".repeat(100_000);
        let report = Report::new("versions", "system", &crash, log.clone());

        let copied = report.for_issue();

        assert!(copied.len() <= MAX_ISSUE, "{}", copied.len());
        assert!(copied.len() > MAX_ISSUE - 100, "{}", copied.len());
        assert!(copied.starts_with("versions\nsystem ("));
        assert!(copied.contains("### Crash\n"));
        assert!(copied.contains("line 19999 \u{e9}\n"));
        let first = copied.lines().skip_while(|line| *line != "### Log").nth(2);
        assert!(first.unwrap().starts_with("line "), "{first:?}");
        assert!(report.whole().contains(&log));
    }

    #[test]
    fn a_short_report_is_whole() {
        let report = Report::new("versions", "system", "", "only line\n".into());
        assert_eq!(report.for_issue(), report.whole());
        assert!(report.whole().contains("only line"));
        assert!(!report.whole().contains("Crash"));
    }

    #[test]
    fn says_once_how_the_app_ended() {
        let root = TempDir::new().unwrap();
        let start = || Reporter::open(root.path(), "versions".into());

        let first = start();
        // Without `begin`, another copy of the app may still be running.
        first.end();
        assert_eq!(first.begin().unwrap(), None);
        first.end();

        let killed = start();
        assert_eq!(killed.begin().unwrap(), None);
        let after_kill = start();
        assert_eq!(after_kill.begin().unwrap(), Some(BadEnding::Stopped));

        crash::save(after_kill.crashes(), "versions", "the cause").unwrap();
        // Also before `begin`, for when the torrents can't be opened.
        assert!(start().report().unwrap().whole().contains("the cause"));
        let after_crash = start();
        assert_eq!(after_crash.begin().unwrap(), Some(BadEnding::Crashed));
        let report = after_crash.report().unwrap().whole();
        assert_eq!(report.matches("the cause").count(), 1, "{report}");
        after_crash.end();

        let last = start();
        assert_eq!(last.begin().unwrap(), None);
        assert!(!last.report().unwrap().whole().contains("the cause"));
    }
}
