//! A second process that waits beside the app. If the app crashes, it writes the report, because a
//! crashed process can't be trusted to do that itself.

use super::{crash, crash_hook, private::scrub_panic, stack_trace};
use anyhow::{Context, Result, ensure};
use crash_handler::CrashHandler;
use minidumper::{Client, LoopAction, MinidumpBinary, Server, ServerHandler};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{self, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

/// Starts the app as a helper. Followed by the arguments of `run`.
pub const OPTION: &str = "--crash-helper";
const READY: &str = "ready";

/// Watches this process until it is dropped.
pub struct CrashWatch {
    _handler: CrashHandler,
    /// Closes when this process ends in any way, which ends the helper too.
    _alive: ChildStdin,
}

/// Starts `helper`, which must call `run`, and watches this process. Reports go to `crashes`.
pub fn watch(mut helper: Command, crashes: &Path) -> Result<CrashWatch> {
    fs::create_dir_all(crashes)
        .with_context(|| format!("We couldn't create the folder {}", crashes.display()))?;
    // A path, because all systems support it. Its folder is only for this user.
    let socket = crashes.join(format!("{}.sock", process::id()));
    let mut helper = helper
        .arg(crashes)
        .arg(&socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("We couldn't start the crash helper")?;
    let alive = helper
        .stdin
        .take()
        .context("The crash helper has no input")?;
    let output = helper
        .stdout
        .take()
        .context("The crash helper has no output")?;
    let is_ready = BufReader::new(output)
        .lines()
        .map_while(Result::ok)
        // Test programs print other things first.
        .any(|line| line.ends_with(READY));
    ensure!(is_ready, "The crash helper stopped");
    let client = Client::with_name(socket.as_path().into())
        .context("We couldn't connect to the crash helper")?;
    Ok(CrashWatch {
        _handler: crash_hook::attach(client, helper.id())?,
        _alive: alive,
    })
}

/// Waits until the app ends, and writes a report into `crashes` if it crashes.
pub fn run(crashes: &OsStr, socket: &OsStr, versions: String) -> Result<()> {
    let socket = Path::new(socket);
    let mut server = Server::with_name(socket.into())?;
    let is_over = Arc::new(AtomicBool::new(false));
    let app_ended = Arc::clone(&is_over);
    thread::spawn(move || {
        // Nothing is ever sent. This returns once the app ends, also if it never connected.
        let _ = io::stdin().read_to_end(&mut Vec::new());
        app_ended.store(true, Ordering::Relaxed);
    });
    // After this, the app may stop reading, so nothing else may be printed.
    let mut output = io::stdout();
    writeln!(output, "{READY}")?;
    output.flush()?;
    let handler = Handler {
        crashes: crashes.into(),
        versions,
    };
    server.run(Box::new(handler), &is_over, None)?;
    Ok(())
}

struct Handler {
    crashes: PathBuf,
    versions: String,
}

impl ServerHandler for Handler {
    /// Gives the captured state a file without a name. The system deletes it with this process,
    /// however that ends.
    fn create_minidump_file(&self) -> io::Result<(File, PathBuf)> {
        Ok((tempfile::tempfile_in(&self.crashes)?, PathBuf::new()))
    }

    /// Writes the report while the app still waits, so that it is there before the app can restart.
    fn on_minidump_created(&self, state: Result<MinidumpBinary, minidumper::Error>) -> LoopAction {
        let text = state
            .map_err(Into::into)
            .and_then(|state| read(state.file))
            .and_then(stack_trace::describe)
            .unwrap_or_else(|error| {
                // Errors about files name their folder.
                let error = scrub_panic(&format!("{error:#}"));
                format!("Crash without a stack trace: {error}")
            });
        // There is nobody to tell about an error here. The next start notices the crash anyway.
        let _ = crash::save(&self.crashes, &self.versions, &text);
        LoopAction::Exit
    }

    fn on_message(&self, _: u32, _: Vec<u8>) {}

    fn on_client_disconnected(&self, _: usize) -> LoopAction {
        LoopAction::Exit
    }
}

fn read(mut file: File) -> Result<Vec<u8>> {
    let mut content = Vec::new();
    file.rewind()?;
    file.read_to_end(&mut content)?;
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::{
            AddOptions, Downloads, Draft,
            tests::support::{Torrent, config, content, wait_for},
        },
        libtorrent::{self, State},
    };
    use std::{
        collections::BTreeMap,
        process::{Child, ExitStatus},
    };
    use tempfile::TempDir;

    const FOLDER: &str = "RBITTORRENT_TEST_CRASHES";
    const END: &str = "RBITTORRENT_TEST_END";
    /// In the memory of the process that crashes.
    const SECRET: &str = "My secret film";

    /// Starts this test program again, to run only the ignored test `name`.
    fn start(name: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        let name = format!("core::report::crash_helper::tests::{name}");
        command.args(["--exact", &name, "--ignored", "--nocapture"]);
        command
    }

    /// Lets a process end in the way that `end` says, and returns what it left.
    fn end_app(folder: &Path, end: &str) -> (Child, ExitStatus) {
        let mut app = start("app_that_ends")
            .env(FOLDER, folder)
            .env(END, end)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        if end == "kill" {
            wait_for("the app", || folder.join("watched").exists());
            app.kill().unwrap();
        }
        let status = app.wait().unwrap();
        (app, status)
    }

    /// Everything in the folder except reports and the sign that the app is watched.
    fn leftovers(folder: &Path) -> Vec<PathBuf> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| !path.ends_with("watched"))
            .filter(|path| path.extension().is_none_or(|it| it != "txt"))
            .collect()
    }

    fn check_crash(end: &str, function: &str) {
        let root = TempDir::new().unwrap();
        let (_, status) = end_app(root.path(), end);
        assert!(!status.success());

        // Already there, because the app waits for it.
        let report = crash::take_new_reports(root.path()).unwrap().unwrap();
        assert!(report.contains("test versions"), "{report}");
        assert!(report.contains("   1: "), "{report}");
        // Windows keeps function names in a separate file.
        if cfg!(not(windows)) {
            assert!(report.contains(function), "{report}");
        }
        assert!(!report.contains(SECRET), "{report}");
        let user = dirs::home_dir().unwrap();
        assert!(!report.contains(user.to_str().unwrap()), "{report}");
        wait_for("the helper to end", || leftovers(root.path()).is_empty());
    }

    #[test]
    fn reports_a_crash_in_cpp_code() {
        check_crash("crash", "rbittorrent::Session::pending_requests() const");
    }

    #[test]
    fn reports_a_crash_after_libtorrent_used_files() {
        check_crash(
            "crash while seeding",
            "rbittorrent::Session::pending_requests() const",
        );
    }

    #[test]
    fn leaves_private_details_out_of_a_report_without_a_stack_trace() {
        let root = TempDir::new().unwrap();
        let handler = Handler {
            crashes: root.path().to_owned(),
            versions: "test versions".into(),
        };
        let error = io::Error::other("no room at path \"/home/ana/secret\"");

        handler.on_minidump_created(Err(error.into()));

        let report = crash::take_new_reports(root.path()).unwrap().unwrap();
        assert!(report.contains("Crash without a stack trace: "), "{report}");
        assert!(report.contains("no room"), "{report}");
        assert!(!report.contains("ana"), "{report}");
    }

    /// Opens a torrent whose file is already there, and waits until libtorrent has read it.
    fn seed(root: &Path) -> Downloads {
        // libtorrent reads small files in a simpler way, which doesn't touch signals.
        let data = content(128);
        let torrent = Torrent::new(SECRET, &data, "http://127.0.0.1:1/announce", false);
        let source = root.join("source.torrent");
        fs::write(&source, &torrent.file).unwrap();
        fs::write(root.join(SECRET), &data).unwrap();
        let downloads = Downloads::start(&root.join("torrents.db"), &config(), |_| {}).unwrap();
        let options = AddOptions {
            folder: root,
            priorities: &BTreeMap::new(),
            category: None,
            tags: &[],
        };
        let draft = Draft::read(source.to_str().unwrap()).unwrap();
        downloads.add(&draft, &options).unwrap();
        wait_for("the check", || {
            downloads.torrents()[0].status.state == State::Seeding
        });
        downloads
    }

    #[test]
    fn reports_an_abort() {
        check_crash("abort", "app_that_ends");
    }

    #[test]
    fn reports_a_panic() {
        let root = TempDir::new().unwrap();
        end_app(root.path(), "panic");

        let report = crash::take_new_reports(root.path()).unwrap().unwrap();
        assert!(report.contains("test versions"), "{report}");
        assert!(
            report.contains("crash_helper.rs:") && report.contains(": no film called <text>"),
            "{report}"
        );
        if cfg!(not(windows)) {
            assert!(report.contains("::app_that_ends\n"), "{report}");
        }
        assert!(!report.contains(SECRET), "{report}");
        let user = dirs::home_dir().unwrap();
        assert!(!report.contains(user.to_str().unwrap()), "{report}");
    }

    #[test]
    fn ends_with_an_app_that_was_killed() {
        let root = TempDir::new().unwrap();
        end_app(root.path(), "kill");
        wait_for("the helper to end", || leftovers(root.path()).is_empty());
        assert_eq!(crash::take_new_reports(root.path()).unwrap(), None);
    }

    /// Runs in its own process.
    #[test]
    #[ignore = "started by the other tests"]
    fn app_that_ends() {
        let Some(folder) = std::env::var_os(FOLDER).map(PathBuf::from) else {
            return;
        };
        let _watch = watch(start("helper"), &folder).unwrap();
        let secret = SECRET.to_owned();
        fs::write(folder.join("watched"), "").unwrap();
        match std::env::var(END).unwrap().as_str() {
            "crash" => libtorrent::crash(),
            "crash while seeding" => {
                let root = TempDir::new().unwrap();
                let _downloads = seed(root.path());
                libtorrent::crash();
            }
            "abort" => process::abort(),
            "panic" => {
                crash::report_panics(folder, "test versions".into(), None);
                panic!("no film called {secret:?}");
            }
            _ => loop {
                thread::park();
            },
        }
        drop(secret);
    }

    /// Runs in its own process, started by `app_that_ends`.
    #[test]
    #[ignore = "started by app_that_ends"]
    fn helper() {
        // The test program doesn't pass on arguments, so these come from the end of the list.
        let mut arguments: Vec<_> = std::env::args_os().collect();
        let (Some(socket), Some(crashes)) = (arguments.pop(), arguments.pop()) else {
            return;
        };
        if std::env::var_os(FOLDER).is_some() {
            run(&crashes, &socket, "test versions".into()).unwrap();
        }
    }
}
