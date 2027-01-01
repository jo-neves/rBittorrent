//! The user's torrents: what they can do with them, and what is remembered.

use super::{
    draft::Draft,
    history::{SpeedHistory, Speeds},
    labels::Labels,
    log::{self, Log, LogEntry},
    priority::Priority,
    settings::Settings,
    store::{Store, StoredTorrent},
};
use crate::libtorrent::{
    Command, Config, Details, Engine, Event, EventKind, File, Problem, ProblemKind, ResumeData,
    State, TorrentStatus, Updates,
};
use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc,
        mpsc::{Receiver, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

const WAITING_UPDATES: usize = 64;
const ENGINE_STOPPED: &str =
    "The download engine has stopped. Close rBittorrent and open it again.";

/// The user's torrents. Dropping this saves all progress and closes the engine.
///
/// Except for the methods that only return something, these wait for the disk or the engine, so the
/// interface must call them from a background thread.
pub struct Downloads {
    pub(super) shared: Arc<Shared>,
    /// `None` once closed.
    engine: Mutex<Option<Engine>>,
    recorder: Mutex<Option<JoinHandle<()>>>,
}

/// What `Downloads` tells its owner, from any thread.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    /// Something that `Downloads` returns is different now.
    Changed,
    /// A message to show to the user.
    Problem(String),
}

/// A torrent in the user's list.
#[derive(Clone, Debug)]
pub struct Torrent {
    pub status: TorrentStatus,
    pub category: Option<i64>,
    /// Sorted by id.
    pub tags: Vec<i64>,
}

/// How to add a torrent.
pub struct AddOptions<'a> {
    pub folder: &'a Path,
    /// By the file's position in the torrent. Files that are missing here are normal.
    pub priorities: &'a BTreeMap<i32, Priority>,
    pub category: Option<i64>,
    pub tags: &'a [i64],
}

/// What the recorder thread also uses. To call `on_news`, no lock may be held.
pub(super) struct Shared {
    pub(super) store: Mutex<Store>,
    /// Decides which torrents exist: late news about any other torrent is ignored.
    pub(super) torrents: Mutex<BTreeMap<i64, Entry>>,
    pub(super) labels: Mutex<Labels>,
    settings: Mutex<Settings>,
    on_news: Box<dyn Fn(News) + Send + Sync>,
}

/// A torrent and what happened to it since the app started.
pub(super) struct Entry {
    pub(super) torrent: Torrent,
    speeds: SpeedHistory,
    log: Log,
    watched: bool,
    /// Only for watched torrents.
    details: Option<Arc<Details>>,
}

impl Downloads {
    /// Opens the database and continues its torrents. `on_news` is called from other threads.
    pub fn start(
        database: &Path,
        config: &Config,
        on_news: impl Fn(News) + Send + Sync + 'static,
    ) -> Result<Self> {
        let store = Store::open(database)?;
        let saved = store.torrents()?;
        let labels = store.labels()?;
        let settings = Settings::load(&store)?;
        let shared = Arc::new(Shared {
            store: Mutex::new(store),
            torrents: Mutex::new(BTreeMap::new()),
            labels: Mutex::new(labels),
            settings: Mutex::new(settings),
            on_news: Box::new(on_news),
        });

        let (sender, updates) = sync_channel(WAITING_UPDATES);
        let engine =
            Engine::start(config, sender).context("We couldn't start the download engine")?;
        let recorder = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || shared.record(&updates))
        };
        let downloads = Self {
            shared,
            engine: Mutex::new(Some(engine)),
            recorder: Mutex::new(Some(recorder)),
        };
        let count = saved.len();
        for torrent in saved {
            downloads.open(torrent, Log::default())?;
        }
        tracing::info!("Opened {count} saved torrents");
        Ok(downloads)
    }

    /// Saves all progress and stops. Afterwards, nothing can be changed anymore.
    pub fn close(&self) {
        // The engine sends its last progress while it closes, and the recorder saves it.
        let engine = self.engine.lock().take();
        drop(engine);
        let recorder = self.recorder.lock().take();
        if let Some(recorder) = recorder {
            // A panic has already been printed, and there is nothing left to save.
            let _ = recorder.join();
        }
    }

    /// Adds a torrent and starts it. Returns its id.
    pub fn add(&self, draft: &Draft, options: &AddOptions) -> Result<i64> {
        match self.try_add(draft, options) {
            Ok(id) => {
                tracing::info!("Torrent {id} added");
                Ok(id)
            }
            Err(error) => {
                tracing::error!("We couldn't add a torrent: {error:#}");
                Err(error)
            }
        }
    }

    fn try_add(&self, draft: &Draft, options: &AddOptions) -> Result<i64> {
        let torrent = draft.parse(options.folder, options.priorities)?;
        let mut tags = options.tags.to_vec();
        tags.sort_unstable();
        let id = self
            .shared
            .store
            .lock()
            .insert(&torrent, options.category, &tags)?;
        let stored = StoredTorrent {
            id,
            name: torrent.name,
            resume_data: torrent.resume_data,
            category: options.category,
            tags,
        };
        // Before the engine gets the torrent, so that this is always the first entry.
        let mut log = Log::default();
        log.add("Added".to_owned());
        if let Err(error) = self.open(stored, log) {
            // Otherwise, adding it again would be refused.
            self.shared.torrents.lock().remove(&id);
            self.shared.store.lock().remove(id)?;
            return Err(error);
        }
        self.shared.changed();
        Ok(id)
    }

    /// Stops a torrent until it is resumed, also after a restart.
    pub fn pause(&self, id: i64) -> Result<()> {
        self.check_exists(id)?;
        tracing::info!("Torrent {id}: pause");
        self.send(Command::Pause(id))
    }

    /// Continues a torrent that was paused or stopped by an error.
    pub fn resume(&self, id: i64) -> Result<()> {
        self.check_exists(id)?;
        tracing::info!("Torrent {id}: resume");
        self.send(Command::Resume(id))
    }

    /// Removes a torrent, and its downloaded files if `delete_files` is set.
    pub fn remove(&self, id: i64, delete_files: bool) -> Result<()> {
        self.check_exists(id)?;
        // First, so that a crash right after this can't bring the torrent back.
        self.shared.store.lock().remove(id)?;
        let removed = self.shared.torrents.lock().remove(&id);
        let files = if delete_files { " with its files" } else { "" };
        tracing::info!("Torrent {id} removed{files}");
        self.shared.changed();
        let sent = self.send(Command::Remove {
            id,
            name: removed.map_or_else(String::new, |entry| entry.torrent.status.name),
            delete_files,
        });
        // The torrent is gone from the list, so nothing else would tell the user about its files.
        ensure!(
            sent.is_ok() || !delete_files,
            "We removed the torrent, but couldn't delete its files, because the download engine has stopped. Delete them yourself, then close rBittorrent and open it again."
        );
        sent
    }

    /// Sets the priority of a torrent's files, by their position in the torrent.
    pub fn set_file_priority(&self, id: i64, files: Vec<i32>, priority: Priority) -> Result<()> {
        self.check_exists(id)?;
        tracing::info!(
            "Torrent {id}: set the priority of {} files to {}",
            files.len(),
            priority.level()
        );
        // The engine confirms this within a second. Until then, show what the user chose.
        if let Some(entry) = self.shared.torrents.lock().get_mut(&id)
            && let Some(details) = &mut entry.details
        {
            prioritize(&mut Arc::make_mut(details).files, &files, priority);
        }
        self.shared.changed();
        self.send(Command::SetFilePriority {
            id,
            files,
            priority: priority.level(),
        })
    }

    /// Fetches the details of exactly these torrents from now on.
    pub fn watch(&self, ids: Vec<i64>) -> Result<()> {
        for (id, entry) in self.shared.torrents.lock().iter_mut() {
            entry.watched = ids.contains(id);
            if !entry.watched {
                entry.details = None;
            }
        }
        self.send(Command::Watch(ids))
    }

    /// Saves the settings and applies them.
    pub fn save_settings(&self, settings: Settings) -> Result<()> {
        settings.save(&mut self.shared.store.lock())?;
        settings.log_changes(&self.settings());
        *self.shared.settings.lock() = settings;
        self.shared.changed();
        Ok(())
    }

    /// Returns the current settings.
    pub fn settings(&self) -> Settings {
        self.shared.settings.lock().clone()
    }

    /// Returns every torrent, oldest first.
    pub fn torrents(&self) -> Vec<Torrent> {
        let torrents = self.shared.torrents.lock();
        torrents
            .values()
            .map(|entry| entry.torrent.clone())
            .collect()
    }

    /// Returns a watched torrent's details, once the engine has sent them.
    pub fn details(&self, id: i64) -> Option<Arc<Details>> {
        self.shared.torrents.lock().get(&id)?.details.clone()
    }

    /// Returns a torrent's log since the app started, oldest entry first.
    pub fn log(&self, id: i64) -> Vec<Arc<LogEntry>> {
        let torrents = self.shared.torrents.lock();
        torrents
            .get(&id)
            .map_or_else(Vec::new, |entry| entry.log.entries())
    }

    /// Returns a torrent's speeds in each of the last `SPEED_SECONDS`, oldest first.
    pub fn speeds(&self, id: i64) -> Vec<Speeds> {
        let torrents = self.shared.torrents.lock();
        torrents
            .get(&id)
            .map_or_else(Vec::new, |entry| entry.speeds.per_second(Instant::now()))
    }

    #[cfg(test)]
    pub(super) fn saved_resume_data(&self) -> Vec<Vec<u8>> {
        let torrents = self.shared.store.lock().torrents().unwrap();
        torrents
            .into_iter()
            .map(|torrent| torrent.resume_data)
            .collect()
    }

    /// Hands a saved torrent to the engine. `log` is what already happened to it.
    fn open(&self, torrent: StoredTorrent, log: Log) -> Result<()> {
        let StoredTorrent {
            id,
            name,
            resume_data,
            category,
            tags,
        } = torrent;
        // The engine replaces this with the real status within a second.
        let status = TorrentStatus {
            id,
            name: name.clone(),
            state: State::Checking,
            paused: false,
            error: String::new(),
            done: 0,
            wanted: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
        };
        let entry = Entry {
            torrent: Torrent {
                status,
                category,
                tags,
            },
            speeds: SpeedHistory::default(),
            log,
            watched: false,
            details: None,
        };
        self.shared.torrents.lock().insert(id, entry);
        self.send(Command::Add {
            id,
            name,
            resume_data,
        })
    }

    /// Fails if the torrent was removed or never existed.
    pub(super) fn check_exists(&self, id: i64) -> Result<()> {
        let exists = self.shared.torrents.lock().contains_key(&id);
        ensure!(exists, "There's no torrent {id}.");
        Ok(())
    }

    /// Queues a command, or fails if the engine has stopped.
    fn send(&self, command: Command) -> Result<()> {
        let sent = self
            .engine
            .lock()
            .as_ref()
            .is_some_and(|engine| engine.send(command));
        ensure!(sent, "{ENGINE_STOPPED}");
        Ok(())
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        self.close();
    }
}

impl Shared {
    /// Tells the owner to read everything again.
    pub(super) fn changed(&self) {
        (self.on_news)(News::Changed);
    }

    /// Adds a line to a torrent's log.
    fn log(&self, id: i64, text: String) {
        if let Some(entry) = self.torrents.lock().get_mut(&id) {
            entry.log.add(text);
        }
    }

    /// Keeps the database and the list of torrents up to date until the engine closes.
    fn record(&self, updates: &Receiver<Updates>) {
        // libtorrent reports each change once, so progress that couldn't be saved is kept here.
        let mut unsaved = BTreeMap::new();
        for mut update in updates {
            let resume_data = std::mem::take(&mut update.resume_data);
            let problems = std::mem::take(&mut update.problems);
            self.apply(update);
            if !resume_data.is_empty() {
                unsaved.extend(resume_data.into_iter().map(|data| (data.id, data)));
                self.save(&mut unsaved);
            }
            for problem in &problems {
                log_problem(problem);
                let message = describe(problem);
                self.log(problem.id, message.clone());
                (self.on_news)(News::Problem(message));
            }
            self.changed();
        }
        if !unsaved.is_empty() {
            self.save(&mut unsaved);
        }
    }

    /// Applies what is only kept in memory.
    fn apply(&self, update: Updates) {
        let now = Instant::now();
        let mut torrents = self.torrents.lock();
        for status in update.statuses {
            if let Some(entry) = torrents.get_mut(&status.id) {
                let speeds = Speeds {
                    download: status.download_rate,
                    upload: status.upload_rate,
                };
                entry.speeds.record(now, speeds);
                entry.torrent.status = status;
            }
        }
        for event in &update.events {
            log_event(event);
            if let Some(entry) = torrents.get_mut(&event.id) {
                entry.log.add(log::describe(event));
            }
        }
        for details in update.details {
            if let Some(entry) = torrents.get_mut(&details.id)
                && entry.watched
            {
                entry.details = Some(Arc::new(details));
            }
        }
    }

    /// Saves and clears `unsaved`, or keeps it for the next try if that fails.
    fn save(&self, unsaved: &mut BTreeMap<i64, ResumeData>) {
        // A separate statement, so that the database isn't locked while `on_news` runs.
        let result = self.store.lock().save(unsaved.values());
        match result {
            Ok(()) => unsaved.clear(),
            Err(error) => {
                tracing::error!("We couldn't save the progress: {error:#}");
                (self.on_news)(News::Problem(format!(
                    "We couldn't save your progress: {error:#}. Check that your disk isn't full."
                )));
            }
        }
    }
}

/// Puts an event in the app's log. Unlike the torrent's own log, this may be shared, so it leaves
/// out the event's subject and anything that a tracker said.
fn log_event(event: &Event) {
    let id = event.id;
    match event.kind {
        EventKind::Checked => tracing::info!("Torrent {id}: checked the files"),
        EventKind::Resumed => tracing::info!("Torrent {id} resumed"),
        EventKind::Paused => tracing::info!("Torrent {id} paused"),
        EventKind::DetailsReceived => tracing::info!("Torrent {id}: got its details"),
        EventKind::Finished => tracing::info!("Torrent {id} finished downloading"),
        EventKind::TrackerFailed => tracing::warn!("Torrent {id}: a tracker isn't working"),
        EventKind::PieceFailed => tracing::warn!("Torrent {id}: got a damaged piece"),
        _ => tracing::error!("Torrent {id} stopped: {}", cause(&event.reason)),
    }
}

/// Puts a problem in the app's log, without its subject.
fn log_problem(problem: &Problem) {
    let id = problem.id;
    let cause = cause(&problem.reason);
    match problem.kind {
        ProblemKind::Add => tracing::error!("Torrent {id}: we couldn't start it: {cause}"),
        ProblemKind::Save => {
            tracing::error!("Torrent {id}: we couldn't save its progress: {cause}");
        }
        ProblemKind::SetPriority => {
            tracing::error!("Torrent {id}: we couldn't change file priorities: {cause}");
        }
        ProblemKind::DeleteFiles => tracing::error!("We couldn't delete files: {cause}"),
        ProblemKind::Listen => tracing::error!("We couldn't accept connections: {cause}"),
        _ => tracing::error!("The download engine stopped: {cause}"),
    }
}

/// Returns what went wrong, without the file name that libtorrent can put in front of it.
fn cause(reason: &str) -> &str {
    reason.rsplit(": ").next().unwrap_or(reason)
}

/// Explains a problem to the user.
fn describe(problem: &Problem) -> String {
    let Problem {
        kind,
        subject,
        reason,
        ..
    } = problem;
    // A magnet link doesn't have to include a name.
    let subject = match subject.as_str() {
        "" => "an unnamed torrent",
        subject => subject,
    };
    match *kind {
        ProblemKind::Add => {
            format!("We couldn't start {subject}: {reason}. Remove it, then add it again.")
        }
        ProblemKind::Save => format!(
            "We couldn't save the progress of {subject}: {reason}. Pause and resume it to try again."
        ),
        ProblemKind::SetPriority => format!(
            "We couldn't change the file priorities of {subject}: {reason}. Check that your disk isn't full, then try again."
        ),
        ProblemKind::DeleteFiles => {
            format!("We couldn't delete the files of {subject}: {reason}. Delete them yourself.")
        }
        ProblemKind::Listen => format!(
            "Other people can't connect to you through {subject}: {reason}. Check that no other app uses this port, then open rBittorrent again."
        ),
        _ => format!("{ENGINE_STOPPED} ({reason})"),
    }
}

/// Sets the priority of the files whose positions in the torrent are in `chosen`.
fn prioritize(files: &mut [File], chosen: &[i32], priority: Priority) {
    // A set, because a torrent can have many thousands of files.
    let chosen: BTreeSet<_> = chosen.iter().collect();
    for file in files {
        if chosen.contains(&file.info.index) {
            file.priority = priority.level();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::report::logged;
    use crate::libtorrent::{ParsedTorrent, TorrentFile};
    use std::time::Duration;
    use tempfile::TempDir;

    #[test]
    fn names_torrents_without_a_name_in_problems() {
        let message = describe(&Problem {
            id: 1,
            kind: ProblemKind::Add,
            subject: String::new(),
            reason: "broken".into(),
        });
        assert!(message.starts_with("We couldn't start an unnamed torrent: broken."));
    }

    #[test]
    fn logs_events_and_problems_without_private_details() {
        let folder = TempDir::new().unwrap();
        let shared = Shared {
            store: Mutex::new(Store::open(&folder.path().join("torrents.db")).unwrap()),
            torrents: Mutex::new(BTreeMap::new()),
            labels: Mutex::new(Labels::default()),
            settings: Mutex::new(Settings::initial()),
            on_news: Box::new(|_| ()),
        };
        let event = |kind, subject: &str, reason: &str| Event {
            id: 7,
            kind,
            subject: subject.into(),
            reason: reason.into(),
        };
        let problem = |kind, subject: &str, reason: &str| Problem {
            id: 7,
            kind,
            subject: subject.into(),
            reason: reason.into(),
        };
        let (sender, updates) = sync_channel(1);
        sender
            .send(Updates {
                events: vec![
                    event(EventKind::Finished, "", ""),
                    event(
                        EventKind::TrackerFailed,
                        "https://t.example/secretkey",
                        "secretkey isn't registered for Secret film",
                    ),
                    event(
                        EventKind::Stopped,
                        "",
                        "Secret film: part 1/Secret: file.mkv: No space left on device",
                    ),
                ],
                problems: vec![
                    problem(ProblemKind::Save, "Secret film", "Input/output error"),
                    problem(
                        ProblemKind::Listen,
                        "192.168.1.5 port 6881",
                        "Address in use",
                    ),
                ],
                ..Updates::default()
            })
            .unwrap();
        drop(sender);

        let log = logged(&folder.path().join("logs"), || shared.record(&updates));

        for expected in [
            "INFO Torrent 7 finished downloading",
            "WARN Torrent 7: a tracker isn't working",
            "ERROR Torrent 7 stopped: No space left on device",
            "ERROR Torrent 7: we couldn't save its progress: Input/output error",
            "ERROR We couldn't accept connections: Address in use",
        ] {
            assert!(log.contains(expected), "missing {expected:?} in {log}");
        }
        for private in ["ecret", "192.168", "t.example"] {
            assert!(!log.contains(private), "{private:?} in {log}");
        }
    }

    #[test]
    fn saves_progress_later_if_the_database_refuses_it() {
        let folder = TempDir::new().unwrap();
        let mut store = Store::open(&folder.path().join("torrents.db")).unwrap();
        let torrent = ParsedTorrent {
            name: "film".into(),
            info_hash_v1: vec![1; 20],
            info_hash_v2: Vec::new(),
            resume_data: vec![1],
            files: Vec::new(),
        };
        let id = store.insert(&torrent, None, &[]).unwrap();
        store.set_read_only(true);
        let (news, received) = std::sync::mpsc::channel();
        let shared = Arc::new_cyclic(|shared: &std::sync::Weak<Shared>| {
            let shared = shared.clone();
            Shared {
                store: Mutex::new(store),
                torrents: Mutex::new(BTreeMap::new()),
                labels: Mutex::new(Labels::default()),
                settings: Mutex::new(Settings::initial()),
                on_news: Box::new(move |item| {
                    // Also proves that the database isn't locked here.
                    let shared = shared.upgrade().unwrap();
                    shared.store.try_lock().unwrap().set_read_only(false);
                    news.send(item).unwrap();
                }),
            }
        });
        let (sender, updates) = sync_channel(1);
        let progress = ResumeData {
            id,
            name: "film".into(),
            info_hash_v1: vec![1; 20],
            info_hash_v2: Vec::new(),
            data: vec![2],
        };
        sender
            .send(Updates {
                resume_data: vec![progress],
                ..Updates::default()
            })
            .unwrap();
        drop(sender);

        shared.record(&updates);

        let problems: Vec<_> = received
            .try_iter()
            .filter(|news| *news != News::Changed)
            .collect();
        assert!(
            matches!(&problems[..], [News::Problem(text)] if text.starts_with("We couldn't save your progress")),
            "{problems:?}"
        );
        let saved = shared.store.lock().torrents().unwrap();
        assert_eq!(saved[0].resume_data, [2]);
    }

    #[test]
    fn prioritizes_very_many_files_quickly() {
        const FILES: i32 = 50_000;
        let mut files: Vec<_> = (0..FILES)
            .map(|index| File {
                info: TorrentFile {
                    index,
                    path: String::new(),
                    size: 0,
                },
                done: 0,
                priority: Priority::Normal.level(),
            })
            .collect();
        let even: Vec<_> = (0..FILES).step_by(2).collect();

        let start = Instant::now();
        prioritize(&mut files, &even, Priority::Skip);
        let elapsed = start.elapsed();

        for file in files {
            let expected = if file.info.index % 2 == 0 {
                Priority::Skip
            } else {
                Priority::Normal
            };
            assert_eq!(file.priority, expected.level(), "file {}", file.info.index);
        }
        // Searching a list for every file takes far longer. The interface would wait for it.
        assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
    }
}
