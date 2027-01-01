//! Reports about crashes, kept on this computer for the user to send.

use anyhow::{Context, Result};
use jiff::ZonedDateTime;
use std::{
    backtrace::Backtrace,
    fs,
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
};

const KEPT_REPORTS: usize = 10;
/// Marks a report that the user hasn't been told about.
const NEW: &str = "new.txt";

/// Writes a report into `folder` whenever a thread panics. `versions` goes into the report.
pub fn report_panics(folder: PathBuf, versions: String) {
    let print = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        print(panic);
        if let Err(error) = write(&folder, &describe(panic, &versions)) {
            eprintln!("{error:#}");
        }
    }));
}

/// Returns the newest report that wasn't returned before, and deletes the oldest ones.
pub fn take_new_report(folder: &Path) -> Result<Option<PathBuf>> {
    if !folder.exists() {
        return Ok(None);
    }
    let mut reports = Vec::new();
    for entry in fs::read_dir(folder)? {
        reports.push(entry?.path());
    }
    // Names start with the time, so this also sorts by age.
    reports.sort();
    let mut newest = None;
    for report in &mut reports {
        let Some(name) = report.to_str().and_then(|name| name.strip_suffix(NEW)) else {
            continue;
        };
        let seen = PathBuf::from(format!("{name}txt"));
        fs::rename(&*report, &seen)?;
        report.clone_from(&seen);
        newest = Some(seen);
    }
    let too_many = reports.len().saturating_sub(KEPT_REPORTS);
    for report in &reports[..too_many] {
        fs::remove_file(report)?;
    }
    Ok(newest)
}

fn describe(panic: &PanicHookInfo, versions: &str) -> String {
    format!(
        "{versions}\n{} {}\n\n{panic}\n\n{}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        Backtrace::force_capture()
    )
}

fn write(folder: &Path, report: &str) -> Result<()> {
    let name = ZonedDateTime::now()
        .strftime("%Y-%m-%d %H-%M-%S%.6f")
        .to_string();
    let path = folder.join(format!("{name}.{NEW}"));
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(&path, report))
        .with_context(|| format!("We couldn't save a crash report in {}", folder.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn returns_each_report_once() {
        let root = TempDir::new().unwrap();
        let folder = root.path().join("crashes");
        assert_eq!(take_new_report(&folder).unwrap(), None);

        write(&folder, "older").unwrap();
        write(&folder, "newer").unwrap();

        let report = take_new_report(&folder).unwrap().unwrap();
        assert_eq!(fs::read_to_string(report).unwrap(), "newer");
        assert_eq!(take_new_report(&folder).unwrap(), None);
    }

    #[test]
    fn deletes_the_oldest_reports() {
        let root = TempDir::new().unwrap();
        for number in 0..=KEPT_REPORTS {
            write(root.path(), &number.to_string()).unwrap();
        }

        take_new_report(root.path()).unwrap();

        let mut kept: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        kept.sort();
        assert_eq!(kept.len(), KEPT_REPORTS);
        assert!(!kept.contains(&"0".to_owned()), "{kept:?}");
    }
}
