//! The user's torrents: what they can do with them, and what is remembered.

use super::store::Store;
use crate::libtorrent::{
    self, Command, Config, Engine, ParsedTorrent, Problem, ProblemKind, ResumeData, State,
    TorrentStatus, Updates,
};
use anyhow::{Context, Result, anyhow, ensure};
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{self, Path},
    sync::{
        Arc,
        mpsc::{Receiver, sync_channel},
    },
    thread::{self, JoinHandle},
};

const WAITING_UPDATES: usize = 64;
/// Far above any real `.torrent` file. Keeps a video picked by mistake from filling the memory.
const MAX_TORRENT_FILE: u64 = 100_000_000;
const ENGINE_STOPPED: &str =
    "The download engine has stopped. Close rBittorrent and open it again.";

/// The user's torrents. Dropping this saves all progress and closes the engine.
pub struct Downloads {
    shared: Arc<Shared>,
    /// `None` only while closing.
    engine: Option<Engine>,
    recorder: Option<JoinHandle<()>>,
}

/// What the recorder thread also uses.
struct Shared {
    store: Mutex<Store>,
    /// Decides which torrents exist: late news about any other torrent is ignored.
    torrents: Mutex<BTreeMap<i64, TorrentStatus>>,
}

impl Downloads {
    /// Opens the database and continues its torrents. `on_problem` gets messages to show to the
    /// user, from another thread.
    pub fn start(
        database: &Path,
        config: &Config,
        on_problem: impl Fn(String) + Send + 'static,
    ) -> Result<Self> {
        let store = Store::open(database)?;
        let saved = store.torrents()?;
        let shared = Arc::new(Shared {
            store: Mutex::new(store),
            torrents: Mutex::new(BTreeMap::new()),
        });

        let (sender, updates) = sync_channel(WAITING_UPDATES);
        let engine =
            Engine::start(config, sender).context("We couldn't start the download engine")?;
        let recorder = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || shared.record(&updates, on_problem))
        };
        let downloads = Self {
            shared,
            engine: Some(engine),
            recorder: Some(recorder),
        };
        for torrent in saved {
            downloads.open(torrent.id, torrent.name, torrent.resume_data)?;
        }
        Ok(downloads)
    }

    /// Adds a magnet link or the path of a `.torrent` file, and starts downloading into `folder`.
    pub fn add(&self, source: &str, folder: &Path) -> Result<i64> {
        let torrent = parse(source, folder)?;
        let id = self.shared.store.lock().insert(&torrent)?;
        self.open(id, torrent.name, torrent.resume_data)?;
        Ok(id)
    }

    /// Stops a torrent until it is resumed, also after a restart.
    pub fn pause(&self, id: i64) -> Result<()> {
        self.check_exists(id)?;
        self.send(Command::Pause(id))
    }

    /// Continues a torrent that was paused or stopped by an error.
    pub fn resume(&self, id: i64) -> Result<()> {
        self.check_exists(id)?;
        self.send(Command::Resume(id))
    }

    /// Removes a torrent, and its downloaded files if `delete_files` is set.
    pub fn remove(&self, id: i64, delete_files: bool) -> Result<()> {
        self.check_exists(id)?;
        // First, so that a crash right after this can't bring the torrent back.
        self.shared.store.lock().remove(id)?;
        self.shared.torrents.lock().remove(&id);
        self.send(Command::Remove { id, delete_files })
    }

    /// Returns every torrent, oldest first.
    pub fn torrents(&self) -> Vec<TorrentStatus> {
        self.shared.torrents.lock().values().cloned().collect()
    }

    #[cfg(test)]
    pub(super) fn saved_resume_data(&self) -> Vec<Vec<u8>> {
        let torrents = self.shared.store.lock().torrents().unwrap();
        torrents
            .into_iter()
            .map(|torrent| torrent.resume_data)
            .collect()
    }

    /// Hands a saved torrent to the engine.
    fn open(&self, id: i64, name: String, resume_data: Vec<u8>) -> Result<()> {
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
        self.shared.torrents.lock().insert(id, status);
        self.send(Command::Add {
            id,
            name,
            resume_data,
        })
    }

    /// Fails if the torrent was removed or never existed.
    fn check_exists(&self, id: i64) -> Result<()> {
        let exists = self.shared.torrents.lock().contains_key(&id);
        ensure!(exists, "There's no torrent {id}.");
        Ok(())
    }

    /// Queues a command, or fails if the engine has stopped.
    fn send(&self, command: Command) -> Result<()> {
        let sent = self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.send(command));
        ensure!(sent, "{ENGINE_STOPPED}");
        Ok(())
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        // The engine sends its last progress while it closes, and the recorder saves it.
        drop(self.engine.take());
        if let Some(recorder) = self.recorder.take() {
            // A panic has already been printed, and there is nothing left to save.
            let _ = recorder.join();
        }
    }
}

impl Shared {
    /// Keeps the database and the list of torrents up to date until the engine closes.
    fn record(&self, updates: &Receiver<Updates>, on_problem: impl Fn(String)) {
        // libtorrent reports each change once, so progress that couldn't be saved is kept here.
        let mut unsaved = BTreeMap::new();
        for update in updates {
            {
                let mut torrents = self.torrents.lock();
                for status in update.statuses {
                    if let Some(torrent) = torrents.get_mut(&status.id) {
                        *torrent = status;
                    }
                }
            }
            if !update.resume_data.is_empty() {
                unsaved.extend(update.resume_data.into_iter().map(|data| (data.id, data)));
                self.save(&mut unsaved, &on_problem);
            }
            for problem in &update.problems {
                on_problem(describe(problem));
            }
        }
        if !unsaved.is_empty() {
            self.save(&mut unsaved, &on_problem);
        }
    }

    /// Saves and clears `unsaved`, or keeps it for the next try if that fails.
    fn save(&self, unsaved: &mut BTreeMap<i64, ResumeData>, on_problem: &impl Fn(String)) {
        // A separate statement, so that the database isn't locked while `on_problem` runs.
        let result = self.store.lock().save(unsaved.values());
        match result {
            Ok(()) => unsaved.clear(),
            Err(error) => on_problem(format!(
                "We couldn't save your progress: {error:#}. Check that your disk isn't full."
            )),
        }
    }
}

/// Reads a magnet link or `.torrent` file that the user picked.
fn parse(source: &str, folder: &Path) -> Result<ParsedTorrent> {
    // libtorrent would read a relative folder from wherever the app is started next time.
    let folder = path::absolute(folder).context("We couldn't find the download folder")?;
    let folder = folder.to_str().ok_or_else(|| {
        anyhow!("We can't use this download folder, because its name isn't valid text. Choose another one.")
    })?;
    if source
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("magnet:"))
    {
        return libtorrent::parse_magnet_link(source, folder)
            .context("This magnet link isn't valid. Copy the whole link and try again");
    }
    let file = read_torrent_file(source)?;
    libtorrent::parse_torrent_file(&file, folder)
        .context("This isn't a valid .torrent file. Try downloading it again")
}

/// Reads a file, unless it is too big to be a `.torrent` file.
fn read_torrent_file(path: &str) -> Result<Vec<u8>> {
    let could_not_open = || format!("We couldn't open {path}");
    let mut reader = File::open(path)
        .with_context(could_not_open)?
        .take(MAX_TORRENT_FILE);
    let mut file = Vec::new();
    reader.read_to_end(&mut file).with_context(could_not_open)?;
    ensure!(
        reader.limit() > 0,
        "{path} is too big to be a .torrent file. Choose another file."
    );
    Ok(file)
}

/// Explains a problem to the user.
fn describe(problem: &Problem) -> String {
    let Problem {
        kind,
        subject,
        reason,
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
        ProblemKind::DeleteFiles => {
            format!("We couldn't delete the files of {subject}: {reason}. Delete them yourself.")
        }
        ProblemKind::Listen => format!(
            "Other people can't connect to you through {subject}: {reason}. Check that no other app uses this port, then open rBittorrent again."
        ),
        _ => format!("{ENGINE_STOPPED} ({reason})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn names_torrents_without_a_name_in_problems() {
        let message = describe(&Problem {
            kind: ProblemKind::Add,
            subject: String::new(),
            reason: "broken".into(),
        });
        assert!(message.starts_with("We couldn't start an unnamed torrent: broken."));
    }

    #[test]
    fn refuses_files_that_are_too_big() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("video.mkv");
        File::create(&path)
            .unwrap()
            .set_len(MAX_TORRENT_FILE)
            .unwrap();

        let error = read_torrent_file(path.to_str().unwrap()).unwrap_err();

        assert!(error.to_string().contains("too big"), "{error}");
    }

    #[test]
    fn saves_progress_later_if_the_database_refuses_it() {
        let folder = TempDir::new().unwrap();
        let store = Store::open(&folder.path().join("torrents.db")).unwrap();
        let id = store
            .insert(&ParsedTorrent {
                name: "film".into(),
                info_hash_v1: vec![1; 20],
                info_hash_v2: Vec::new(),
                resume_data: vec![1],
            })
            .unwrap();
        store.set_read_only(true);
        let shared = Shared {
            store: Mutex::new(store),
            torrents: Mutex::new(BTreeMap::new()),
        };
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

        let problems = Mutex::new(Vec::new());
        shared.record(&updates, |problem| {
            problems.lock().push(problem);
            // Also proves that the database isn't locked here.
            shared.store.try_lock().unwrap().set_read_only(false);
        });

        let problems = problems.into_inner();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("We couldn't save your progress"));
        let saved = shared.store.lock().torrents().unwrap();
        assert_eq!(saved[0].resume_data, [2]);
    }
}
