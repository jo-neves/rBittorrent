//! Reports about crashes, kept on this computer for the user to send.

use super::{app_log::AppLog, private::scrub_panic};
use anyhow::{Context, Result};
use backtrace::{Backtrace, BacktraceFrame};
use jiff::ZonedDateTime;
use std::{
    fmt::Write as _,
    fs,
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
};

const KEPT_REPORTS: usize = 10;
/// Marks a report that the user hasn't been told about.
const NEW: &str = ".new.txt";
const SEEN: &str = ".txt";

/// Writes a report into `folder` whenever a thread panics. `versions` goes into the report.
pub fn report_panics(folder: PathBuf, versions: String, log: Option<AppLog>) {
    let print = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        print(panic);
        let text = describe(panic, &Backtrace::new());
        if let Err(error) = save(&folder, &versions, &text) {
            eprintln!("{error:#}");
        }
        tracing::error!("The app crashed. The crash report says where");
        if let Some(log) = &log {
            log.flush();
        }
    }));
}

/// Saves a report that the user hasn't been told about.
pub fn save(folder: &Path, versions: &str, text: &str) -> Result<()> {
    let time = ZonedDateTime::now();
    let path = folder.join(file_name(&time));
    let report = format!(
        "{}\n{versions}\n{text}\n",
        time.strftime("%Y-%m-%d %H:%M:%S")
    );
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(&path, report))
        .with_context(|| format!("We couldn't save a crash report in {}", folder.display()))
}

/// Names the report of a crash at `time`.
fn file_name(time: &ZonedDateTime) -> String {
    // In UTC, because the names sort the reports, and local time can go back.
    let name = time.timestamp().strftime("%Y-%m-%d %H-%M-%S%.6f");
    format!("{name}{NEW}")
}

/// Returns the reports that the user hasn't been told about, oldest first: one crash can cause the
/// next. They stay new.
pub fn new_reports(folder: &Path) -> Result<Option<String>> {
    let reports = files(folder)?
        .iter()
        .filter(|path| is_new(path))
        .map(fs::read_to_string)
        .collect::<Result<Vec<_>, _>>()
        .context("We couldn't read the crash reports")?;
    Ok((!reports.is_empty()).then(|| reports.join("\n")))
}

/// Like `new_reports`, but returns each report only once. Also deletes the oldest ones.
pub fn take_new_reports(folder: &Path) -> Result<Option<String>> {
    let reports = new_reports(folder)?;
    let mut files = files(folder)?;
    for file in &mut files {
        if let Some(name) = file.to_str().and_then(|name| name.strip_suffix(NEW)) {
            let seen = PathBuf::from(format!("{name}{SEEN}"));
            fs::rename(&*file, &seen)?;
            *file = seen;
        }
    }
    let too_many = files.len().saturating_sub(KEPT_REPORTS);
    for file in &files[..too_many] {
        fs::remove_file(file)?;
    }
    Ok(reports)
}

/// Returns all reports, oldest first.
fn files(folder: &Path) -> Result<Vec<PathBuf>> {
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        // The crash helper's socket is here too.
        if path.extension().is_some_and(|it| it == "txt") {
            files.push(path);
        }
    }
    // Names start with the time in UTC, so this also sorts by age.
    files.sort();
    Ok(files)
}

fn is_new(path: &Path) -> bool {
    path.to_str().is_some_and(|name| name.ends_with(NEW))
}

fn describe(panic: &PanicHookInfo, backtrace: &Backtrace) -> String {
    let message = panic.payload_as_str().unwrap_or("no message");
    let location = panic.location().map(ToString::to_string);
    let mut text = format!(
        "Panic at {}: {}\n\n",
        location.as_deref().unwrap_or("an unknown place"),
        scrub_panic(message),
    );
    for (number, frame) in backtrace.frames().iter().enumerate() {
        // Writing to a string can't fail.
        let _ = writeln!(text, "{number:>4}: {}", describe_frame(frame));
    }
    // Builds on the user's own computer have its folders in the code locations.
    match dirs::home_dir().as_deref().and_then(Path::to_str) {
        Some(home) if home.len() > 1 => text.replace(home, "~"),
        _ => text,
    }
}

/// Names the function, or several if the compiler merged them.
fn describe_frame(frame: &BacktraceFrame) -> String {
    let names: Vec<_> = frame
        .symbols()
        .iter()
        .filter_map(|symbol| Some(format!("{:#}", symbol.name()?)))
        .collect();
    if !names.is_empty() {
        return names.join(" in ");
    }
    // Windows keeps the names in a separate file, which isn't installed. There, the offset is
    // enough to find them later.
    match frame.module_base_address() {
        Some(base) => format!("+{:#x}", frame.ip().addr().wrapping_sub(base.addr())),
        None => "unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn returns_new_reports_once() {
        let root = TempDir::new().unwrap();
        let folder = root.path().join("crashes");
        assert_eq!(take_new_reports(&folder).unwrap(), None);

        save(&folder, "version 1", "cause").unwrap();
        save(&folder, "version 1", "effect").unwrap();
        fs::write(folder.join("1.sock"), "").unwrap();

        // Looking doesn't count as telling the user.
        assert!(new_reports(&folder).unwrap().is_some());
        let reports = take_new_reports(&folder).unwrap().unwrap();
        let (cause, effect) = (reports.find("version 1\ncause"), reports.find("effect"));
        assert!(cause.is_some() && cause < effect, "{reports}");
        assert_eq!(take_new_reports(&folder).unwrap(), None);
        assert_eq!(new_reports(&folder).unwrap(), None);
    }

    #[test]
    fn names_sort_by_time_when_the_clock_goes_back() {
        let summer: ZonedDateTime = "2026-10-25T02:50:00+02:00[+02:00]".parse().unwrap();
        let winter: ZonedDateTime = "2026-10-25T02:10:00+01:00[+01:00]".parse().unwrap();
        assert!(summer < winter);
        assert_eq!(file_name(&summer), "2026-10-25 00-50-00.000000.new.txt");
        assert!(file_name(&summer) < file_name(&winter));
    }

    #[test]
    fn deletes_the_oldest_reports() {
        let root = TempDir::new().unwrap();
        for number in 0..=KEPT_REPORTS {
            save(root.path(), "", &format!("report {number}.")).unwrap();
        }

        take_new_reports(root.path()).unwrap();

        let kept: Vec<_> = files(root.path())
            .unwrap()
            .iter()
            .map(|path| fs::read_to_string(path).unwrap())
            .collect();
        assert_eq!(kept.len(), KEPT_REPORTS);
        assert!(!kept[0].contains("report 0."), "{kept:?}");
    }
}
