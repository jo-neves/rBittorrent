//! The thread that owns the libtorrent session.

use super::{
    Error,
    ffi::{self, Problem, ProblemKind, SessionOptions, State, TorrentStatus, Updates},
};
use cxx::UniquePtr;
use std::{
    collections::BTreeMap,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// How long the engine waits for a command before it looks for news from libtorrent.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
/// Closing gives up on unsaved progress after this long, for example if a disk stops responding.
const SAVE_DEADLINE: Duration = Duration::from_secs(10);
const WAITING_COMMANDS: usize = 64;

/// How a session connects and saves.
pub struct Config {
    /// Addresses and ports for incoming connections, such as `0.0.0.0:6881,[::]:6881`.
    pub listen: String,
    /// Where to join the DHT, as `host:port` separated by commas. Empty turns the DHT off.
    pub dht_nodes: String,
    /// Finds peers on the local network and asks the router to open the port.
    pub use_local_network: bool,
    /// How often progress is saved. A crash or forced kill loses at most this much.
    pub save_interval: Duration,
}

/// What the app can ask the engine to do.
pub enum Command {
    Add {
        id: i64,
        /// Names the torrent if it can't be added.
        name: String,
        resume_data: Vec<u8>,
    },
    Pause(i64),
    Resume(i64),
    Remove {
        id: i64,
        /// Names the torrent if its files can't be deleted.
        name: String,
        delete_files: bool,
    },
    SetFilePriority {
        id: i64,
        /// Positions in the torrent.
        files: Vec<i32>,
        /// As in `File`.
        priority: u8,
    },
    /// Sends the details of exactly these torrents from now on, about once per second.
    Watch(Vec<i64>),
}

/// A running libtorrent session. Dropping it saves all progress and waits for the session to close.
pub struct Engine {
    /// `None` only while closing.
    commands: Option<SyncSender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl Engine {
    /// Starts a session that reports to `updates` until it closes.
    ///
    /// Something must keep reading `updates`: the engine waits while the channel is full.
    pub fn start(config: &Config, updates: SyncSender<Updates>) -> Result<Self, Error> {
        let session = ffi::new_session(&SessionOptions {
            listen: config.listen.clone(),
            dht_nodes: config.dht_nodes.clone(),
            use_local_network: config.use_local_network,
        })?;
        let (commands, received) = sync_channel(WAITING_COMMANDS);
        let worker = Worker {
            session,
            updates,
            save_interval: config.save_interval,
            watched: Vec::new(),
            refused: BTreeMap::new(),
        };
        Ok(Self {
            commands: Some(commands),
            worker: Some(thread::spawn(move || worker.run(&received))),
        })
    }

    /// Queues a command. Returns false if the engine has stopped.
    pub fn send(&self, command: Command) -> bool {
        self.commands
            .as_ref()
            .is_some_and(|commands| commands.send(command).is_ok())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The worker closes the session once nobody can send commands.
        drop(self.commands.take());
        if let Some(worker) = self.worker.take() {
            // A panic has already been printed, and there is nothing left to save.
            let _ = worker.join();
        }
    }
}

struct Worker {
    session: UniquePtr<ffi::Session>,
    updates: SyncSender<Updates>,
    save_interval: Duration,
    watched: Vec<i64>,
    /// The name of each torrent that libtorrent refused, and why.
    refused: BTreeMap<i64, (String, String)>,
}

/// Why the worker should stop.
enum Stop {
    /// Nobody reads the updates anymore.
    Unread,
    Failed(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl Worker {
    /// Works until the engine is dropped, and reports the error if libtorrent fails.
    fn run(mut self, commands: &Receiver<Command>) {
        if let Err(Stop::Failed(error)) = self.work(commands) {
            // If nobody reads the updates, nobody can be told.
            let _ = self.report(0, ProblemKind::Engine, String::new(), error.what());
        }
    }

    /// Applies commands and passes on news until nobody can send commands.
    fn work(&mut self, commands: &Receiver<Command>) -> Result<(), Stop> {
        let mut last_status = Instant::now();
        let mut last_save = Instant::now();
        loop {
            match commands.recv_timeout(POLL_INTERVAL) {
                Ok(command) => self.apply(command)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return self.close(),
            }
            if last_status.elapsed() >= STATUS_INTERVAL {
                self.session.pin_mut().request_statuses()?;
                self.send_details()?;
                last_status = Instant::now();
            }
            if last_save.elapsed() >= self.save_interval {
                self.session.pin_mut().request_changed_resume_data()?;
                last_save = Instant::now();
            }
            self.forward()?;
        }
    }

    /// Runs one command.
    fn apply(&mut self, command: Command) -> Result<(), Stop> {
        let session = self.session.pin_mut();
        match command {
            Command::Add {
                id,
                name,
                resume_data,
            } => {
                if let Err(error) = session.add(id, &resume_data) {
                    self.report_not_added(id, name, &error)?;
                }
            }
            Command::Pause(id) => session.pause(id)?,
            Command::Resume(id) => {
                session.resume(id)?;
                // Without this, resuming a refused torrent would do nothing and say nothing.
                if let Some((name, reason)) = self.refused.get(&id) {
                    self.report(id, ProblemKind::Add, name.clone(), reason)?;
                }
            }
            Command::Remove {
                id,
                name,
                delete_files,
            } => {
                let existed = session.remove(id, delete_files)?;
                self.refused.remove(&id);
                if delete_files && !existed {
                    self.report(
                        0,
                        ProblemKind::DeleteFiles,
                        name,
                        "the torrent never started",
                    )?;
                }
            }
            Command::SetFilePriority {
                id,
                files,
                priority,
            } => session.set_file_priority(id, &files, priority)?,
            Command::Watch(ids) => {
                self.watched = ids;
                // Right away, because the user just asked to see them.
                self.send_details()?;
            }
        }
        Ok(())
    }

    /// Stops all transfers and waits until their progress is saved and removed files are deleted.
    fn close(&mut self) -> Result<(), Stop> {
        self.session.pin_mut().suspend()?;
        self.session.pin_mut().request_changed_resume_data()?;
        let deadline = Instant::now() + SAVE_DEADLINE;
        while self.session.pending_requests() > 0 && Instant::now() < deadline {
            self.forward()?;
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    /// Passes on what libtorrent reported since the last time, if anything.
    fn forward(&mut self) -> Result<(), Stop> {
        let updates = self.session.pin_mut().take_updates()?;
        if updates.statuses.is_empty()
            && updates.resume_data.is_empty()
            && updates.problems.is_empty()
            && updates.events.is_empty()
        {
            return Ok(());
        }
        self.updates.send(updates).map_err(|_| Stop::Unread)
    }

    /// Sends the details of the watched torrents, if there are any.
    fn send_details(&self) -> Result<(), Stop> {
        if self.watched.is_empty() {
            return Ok(());
        }
        let updates = Updates {
            details: self.session.details(&self.watched)?,
            ..Updates::default()
        };
        self.updates.send(updates).map_err(|_| Stop::Unread)
    }

    /// Reports a torrent that libtorrent refused. It has no status of its own, so this sends one.
    fn report_not_added(&mut self, id: i64, name: String, error: &Error) -> Result<(), Stop> {
        let refused = (name.clone(), error.what().to_owned());
        self.refused.insert(id, refused);
        let status = TorrentStatus {
            id,
            name: name.clone(),
            state: State::Checking,
            paused: false,
            error: error.what().to_owned(),
            done: 0,
            wanted: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
        };
        let updates = Updates {
            statuses: vec![status],
            ..Updates::default()
        };
        self.updates.send(updates).map_err(|_| Stop::Unread)?;
        self.report(id, ProblemKind::Add, name, error.what())
    }

    /// Reports a problem that libtorrent doesn't report by itself.
    fn report(
        &self,
        id: i64,
        kind: ProblemKind,
        subject: String,
        reason: &str,
    ) -> Result<(), Stop> {
        let problem = Problem {
            id,
            kind,
            subject,
            reason: reason.to_owned(),
        };
        let updates = Updates {
            problems: vec![problem],
            ..Updates::default()
        };
        self.updates.send(updates).map_err(|_| Stop::Unread)
    }
}
