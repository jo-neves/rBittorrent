//! The app's own log: what it did and which errors it hit, without private details.

use super::private::scrub;
use anyhow::{Context, Result};
use jiff::Timestamp;
use std::{
    fmt::{self, Write as _},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer};

/// The biggest size of each of the two files, in bytes.
const MAX_FILE: u64 = 1_000_000;
const NEWEST: &str = "rbittorrent.log";
const OLDER: &str = "rbittorrent.old.log";

/// Lines that may wait for the disk. Later ones are skipped, and counted.
const WAITING_LINES: usize = 1024;
/// How long closing or crashing may wait for a disk that doesn't respond.
const FLUSH_DEADLINE: Duration = Duration::from_secs(1);

/// Records the app's `tracing` events. Its own thread writes them, so that nothing else waits for
/// the disk.
#[derive(Clone)]
pub struct AppLog {
    sender: SyncSender<Message>,
    skipped: Arc<AtomicUsize>,
}

enum Message {
    Line(String),
    /// Answers once everything before it is written.
    Flush(SyncSender<()>),
}

impl AppLog {
    /// Continues the log in `folder`.
    pub fn open(folder: &Path) -> Result<Self> {
        let skipped = Arc::new(AtomicUsize::new(0));
        let writer = Writer::open(folder, Arc::clone(&skipped))
            .with_context(|| format!("We couldn't open the log in {}", folder.display()))?;
        let (sender, messages) = sync_channel(WAITING_LINES);
        thread::spawn(move || writer.run(&messages));
        Ok(Self { sender, skipped })
    }

    /// Waits until everything logged so far is written, but not long: the disk may be stuck.
    pub fn flush(&self) {
        let deadline = Instant::now() + FLUSH_DEADLINE;
        let (done, written) = sync_channel(1);
        let mut message = Message::Flush(done);
        while let Err(TrySendError::Full(unsent)) = self.sender.try_send(message) {
            if Instant::now() >= deadline {
                return;
            }
            message = unsent;
            thread::sleep(Duration::from_millis(5));
        }
        // Fails if that took too long, and then there is nothing else to try.
        let _ = written.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }

    /// Queues a line, or skips it if the disk can't keep up.
    fn write(&self, line: String) {
        if self.sender.try_send(Message::Line(line)).is_err() {
            self.skipped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl<S: Subscriber> Layer<S> for AppLog {
    /// Other libraries don't know what is private here, so their events are left out.
    fn enabled(&self, metadata: &Metadata<'_>, _: layer::Context<'_, S>) -> bool {
        let is_ours = metadata.target().split("::").next() == Some(env!("CARGO_CRATE_NAME"));
        is_ours && *metadata.level() <= tracing::Level::INFO
    }

    fn on_event(&self, event: &Event<'_>, _: layer::Context<'_, S>) {
        let mut message = Text::default();
        event.record(&mut message);
        self.write(line(event.metadata().level().as_str(), &scrub(&message.0)));
    }
}

/// The message of an event. Events have no other fields.
#[derive(Default)]
struct Text(String);

impl Visit for Text {
    fn record_debug(&mut self, _: &Field, value: &dyn fmt::Debug) {
        // Writing to a string can't fail.
        let _ = write!(self.0, "{value:?}");
    }
}

fn line(level: &str, text: &str) -> String {
    format!("{:.3} {level} {text}", Timestamp::now())
}

/// Returns the whole log, oldest line first. Empty if there is none.
pub fn read(folder: &Path) -> Result<String> {
    let mut log = Vec::new();
    for name in [OLDER, NEWEST] {
        match fs::read(folder.join(name)) {
            Ok(part) => log.extend(part),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("We couldn't read the log"),
        }
    }
    // A power cut can leave half a character at the end.
    Ok(String::from_utf8_lossy(&log).into_owned())
}

struct Writer {
    folder: PathBuf,
    file: File,
    skipped: Arc<AtomicUsize>,
}

impl Writer {
    fn open(folder: &Path, skipped: Arc<AtomicUsize>) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let file = append_to(&folder.join(NEWEST))?;
        Ok(Self {
            folder: folder.to_owned(),
            file,
            skipped,
        })
    }

    /// Writes until nobody can log anymore.
    fn run(mut self, messages: &Receiver<Message>) {
        for message in messages {
            let result = match message {
                Message::Line(line) => self.write(line),
                Message::Flush(done) => {
                    // Nobody waits anymore if the disk took too long.
                    let _ = done.send(());
                    continue;
                }
            };
            if let Err(error) = result.and_then(|()| self.report_skipped()) {
                // The log is the only place for errors, so this one can only go to the terminal.
                eprintln!("We couldn't write to the log: {error}");
            }
        }
    }

    fn report_skipped(&mut self) -> io::Result<()> {
        match self.skipped.swap(0, Ordering::Relaxed) {
            0 => Ok(()),
            skipped => self.write(line("WARN", &format!("Skipped {skipped} log lines"))),
        }
    }

    /// Writes one line right away, so that it survives a crash of the app.
    fn write(&mut self, mut line: String) -> io::Result<()> {
        line.push('\n');
        // Asked each time, because a second copy of the app writes to the same file until it closes.
        let length = line.len() as u64;
        if !has_room(&self.file, length)? {
            self.start_new_file(length)?;
        }
        self.file.write_all(line.as_bytes())
    }

    /// Keeps the full file as the older one, and deletes the one from before it.
    fn start_new_file(&mut self, length: u64) -> io::Result<()> {
        let newest = self.folder.join(NEWEST);
        // A second copy of the app may have done this already. Doing it again would delete the full
        // file instead of the one from before it.
        self.file = append_to(&newest)?;
        if has_room(&self.file, length)? {
            return Ok(());
        }
        fs::rename(&newest, self.folder.join(OLDER))?;
        self.file = append_to(&newest)?;
        Ok(())
    }
}

fn append_to(path: &Path) -> io::Result<File> {
    File::options().create(true).append(true).open(path)
}

/// Checks if a log file stays within its limit with `length` more bytes.
fn has_room(file: &File, length: u64) -> io::Result<bool> {
    Ok(file.metadata()?.len() + length <= MAX_FILE)
}

/// Logs what `log` does on this thread into `folder`, and returns the whole log.
#[cfg(test)]
pub fn logged(folder: &Path, log: impl FnOnce()) -> String {
    use tracing_subscriber::prelude::*;
    // With a single subscriber, tracing lets the first thread that reaches an event decide for all
    // threads whether anyone wants it. Other tests don't, so give their threads a subscriber too.
    // Fails if an earlier test did this already.
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
    let app_log = AppLog::open(folder).unwrap();
    let subscriber = tracing_subscriber::registry().with(app_log.clone());
    tracing::subscriber::with_default(subscriber, log);
    app_log.flush();
    read(folder).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn writes_scrubbed_lines_and_continues_after_a_restart() {
        let root = TempDir::new().unwrap();
        let folder = root.path().join("logs");
        logged(&folder, || tracing::info!("Started"));

        let log = logged(&folder, || {
            tracing::error!("We couldn't open {}", "/home/ana/film\nsecond line");
        });

        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 2, "{log}");
        assert!(lines[0].ends_with("Z INFO Started"), "{log}");
        assert!(
            lines[1].ends_with("Z ERROR We couldn't open <path>"),
            "{log}"
        );
    }

    #[test]
    fn leaves_out_other_libraries() {
        let root = TempDir::new().unwrap();
        let log = logged(root.path(), || {
            tracing::error!(target: "gpui", "someone else");
            tracing::debug!("too much detail");
        });
        assert_eq!(log, "");
    }

    #[test]
    fn keeps_two_files_within_their_limit() {
        let root = TempDir::new().unwrap();
        let text = "word ".repeat(200);
        let log = logged(root.path(), || {
            // More than both files can hold, in parts that fit the queue.
            for number in 0..2_500 {
                tracing::info!("{number} {text}");
                if number % 100 == 0 {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        });

        let files: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .collect();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|&size| size <= MAX_FILE), "{files:?}");
        assert!(log.lines().last().unwrap().contains(" 2499 "));
        assert!(!log.contains(" INFO 0 word"));
    }

    #[test]
    fn a_second_copy_of_the_app_keeps_the_older_file() {
        let root = TempDir::new().unwrap();
        let open = || Writer::open(root.path(), Arc::new(AtomicUsize::new(0))).unwrap();
        let (mut first, mut second) = (open(), open());
        // Almost the whole limit, so that nothing else fits.
        first.write("old ".repeat(249_999)).unwrap();
        first.write("new ".repeat(100_000)).unwrap();

        second.write("from the second copy".into()).unwrap();

        let log = read(root.path()).unwrap();
        assert!(log.starts_with("old "));
        assert!(log.ends_with("new \nfrom the second copy\n"));
    }

    #[test]
    fn counts_lines_that_did_not_fit_the_queue() {
        let (sender, receiver) = sync_channel(1);
        let skipped = Arc::new(AtomicUsize::new(0));
        let log = AppLog {
            sender,
            skipped: Arc::clone(&skipped),
        };
        let root = TempDir::new().unwrap();
        for number in 0..3 {
            log.write(format!("line {number}"));
        }
        drop(log);

        Writer::open(root.path(), skipped).unwrap().run(&receiver);

        let text = read(root.path()).unwrap();
        assert!(text.starts_with("line 0\n"), "{text}");
        assert!(text.contains("WARN Skipped 2 log lines"), "{text}");
    }
}
