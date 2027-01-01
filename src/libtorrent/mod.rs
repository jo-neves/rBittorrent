//! Wrapper around the libtorrent C++ library.
//!
//! This is the only module allowed to contain C++ or `unsafe`. It must not use any other
//! module of this package, so that it can be split into its own package later. CI checks this.
#![allow(unsafe_code)]

mod engine;

pub use cxx::Exception as Error;
pub use engine::{Command, Config, Engine};
pub use ffi::{
    Connection, Details, Event, EventKind, File, ParsedTorrent, Peer, Problem, ProblemKind,
    ResumeData, State, TorrentFile, TorrentStatus, Tracker, TrackerState, Updates,
    libtorrent_version, parse_magnet_link, parse_torrent_file,
};

#[cxx::bridge(namespace = "rbittorrent")]
mod ffi {
    /// A torrent that is ready to be added.
    struct ParsedTorrent {
        /// Empty if a magnet link doesn't include it.
        name: String,
        /// Empty for torrents that only support `BitTorrent` v2.
        info_hash_v1: Vec<u8>,
        /// Empty for torrents that only support `BitTorrent` v1.
        info_hash_v2: Vec<u8>,
        /// Everything libtorrent needs to start or continue the torrent.
        resume_data: Vec<u8>,
        /// Empty for magnet links, which don't include the file list.
        files: Vec<TorrentFile>,
    }

    #[derive(Clone, Debug)]
    struct TorrentFile {
        /// Its position in the torrent. Some are missing, because padding between files is left out.
        index: i32,
        /// Inside the download folder, with `/` between folders on every system.
        path: String,
        /// In bytes.
        size: i64,
    }

    struct SessionOptions {
        listen: String,
        dht_nodes: String,
        use_local_network: bool,
    }

    #[derive(Debug)]
    enum State {
        Checking,
        /// Getting the file list of a magnet link from other people.
        FetchingDetails,
        Downloading,
        Seeding,
    }

    #[derive(Clone, Debug)]
    struct TorrentStatus {
        id: i64,
        name: String,
        state: State,
        paused: bool,
        /// Why the torrent stopped by itself. Empty if it didn't.
        error: String,
        /// Bytes downloaded and verified, out of `wanted`.
        done: i64,
        wanted: i64,
        /// Bytes per second.
        download_rate: i32,
        upload_rate: i32,
        peers: i32,
    }

    /// What is only worth fetching for a torrent that the user is looking at.
    #[derive(Clone, Debug)]
    struct Details {
        id: i64,
        /// Where the files go.
        folder: String,
        /// Like in `ParsedTorrent`.
        info_hash_v1: Vec<u8>,
        info_hash_v2: Vec<u8>,
        /// Bytes of all files together, including skipped ones. 0 while a magnet link has no details.
        size: i64,
        /// Bytes transferred since the torrent was added, also before a restart.
        downloaded: i64,
        uploaded: i64,
        /// Empty while a magnet link has no details.
        files: Vec<File>,
        trackers: Vec<Tracker>,
        peers: Vec<Peer>,
    }

    #[derive(Clone, Debug)]
    struct File {
        info: TorrentFile,
        /// Bytes downloaded and verified.
        done: i64,
        /// From 0, which skips the file, to 7. Files start at 4.
        priority: u8,
    }

    #[derive(Debug)]
    enum TrackerState {
        NotContacted,
        Updating,
        Working,
        Failed,
    }

    #[derive(Clone, Debug)]
    struct Tracker {
        url: String,
        state: TrackerState,
        /// What the tracker said, or why it failed. Often empty.
        message: String,
        /// People the tracker knows. -1 if it didn't say.
        seeds: i32,
        downloaders: i32,
    }

    #[derive(Debug)]
    enum Connection {
        Tcp,
        Utp,
        I2p,
        WebSeed,
    }

    #[derive(Clone, Debug)]
    #[allow(clippy::struct_excessive_bools)] // Independent facts that libtorrent reports.
    struct Peer {
        /// Address and port.
        address: String,
        /// The peer's app, as it names itself. Empty until it does.
        client: String,
        connection: Connection,
        /// The peer connected to us.
        incoming: bool,
        encrypted: bool,
        /// The peer lets us download, and has something we want.
        sends: bool,
        /// We let the peer download, and have something it wants.
        receives: bool,
        /// How much of the torrent the peer has, from 0 to 1.
        progress: f32,
        /// Bytes per second.
        download_rate: i32,
        upload_rate: i32,
    }

    #[derive(Debug)]
    enum EventKind {
        Checked,
        Resumed,
        Paused,
        DetailsReceived,
        Finished,
        /// `subject` is the tracker's address.
        TrackerFailed,
        PieceFailed,
        /// The torrent hit an error and stopped.
        Stopped,
    }

    /// Something that happened to a torrent.
    #[derive(Debug)]
    struct Event {
        id: i64,
        kind: EventKind,
        subject: String,
        reason: String,
    }

    struct ResumeData {
        id: i64,
        /// A magnet link can learn or change its name after it was added.
        name: String,
        /// Like in `ParsedTorrent`. A magnet link can learn its second hash after it was added.
        info_hash_v1: Vec<u8>,
        info_hash_v2: Vec<u8>,
        data: Vec<u8>,
    }

    #[derive(Debug)]
    enum ProblemKind {
        Add,
        Save,
        SetPriority,
        DeleteFiles,
        Listen,
        /// libtorrent failed in a way it can't recover from. Transfers have stopped.
        Engine,
    }

    #[derive(Debug)]
    struct Problem {
        /// The torrent it is about. 0 if it isn't about one, or if the torrent was removed.
        id: i64,
        kind: ProblemKind,
        /// The torrent's name or, for `Listen`, the address. Empty for `Engine`.
        subject: String,
        reason: String,
    }

    /// What changed since the last time.
    #[derive(Default)]
    struct Updates {
        statuses: Vec<TorrentStatus>,
        resume_data: Vec<ResumeData>,
        problems: Vec<Problem>,
        events: Vec<Event>,
        /// One for each watched torrent, or empty if it is too early for new ones.
        details: Vec<Details>,
    }

    unsafe extern "C++" {
        include!("rbittorrent/src/libtorrent/shim.h");

        type Session;

        /// Returns the version of the linked libtorrent, such as `2.0.16.0`.
        fn libtorrent_version() -> String;
        /// Reads the contents of a `.torrent` file. `folder` is where its files will go.
        /// `priorities` has a level for each position, as in `File`. Files past its end are normal.
        fn parse_torrent_file(
            file: &[u8],
            folder: &str,
            priorities: &[u8],
        ) -> Result<ParsedTorrent>;
        /// Reads a magnet link. `folder` is where its files will go.
        fn parse_magnet_link(link: &str, folder: &str) -> Result<ParsedTorrent>;

        fn new_session(options: &SessionOptions) -> Result<UniquePtr<Session>>;
        fn add(self: Pin<&mut Session>, id: i64, resume_data: &[u8]) -> Result<()>;
        // These ignore torrents that don't exist.
        fn pause(self: Pin<&mut Session>, id: i64) -> Result<()>;
        fn resume(self: Pin<&mut Session>, id: i64) -> Result<()>;
        /// Returns false if the torrent doesn't exist, so that nothing was removed or deleted.
        fn remove(self: Pin<&mut Session>, id: i64, delete_files: bool) -> Result<bool>;
        /// Sets the priority of the files at these positions.
        fn set_file_priority(
            self: Pin<&mut Session>,
            id: i64,
            files: &[i32],
            priority: u8,
        ) -> Result<()>;
        /// Returns the details of these torrents. Waits for libtorrent, unlike the requests below.
        fn details(&self, ids: &[i64]) -> Result<Vec<Details>>;
        /// Asks for the status of every torrent that changed.
        fn request_statuses(self: Pin<&mut Session>) -> Result<()>;
        /// Asks for the resume data of every torrent that changed.
        fn request_changed_resume_data(self: Pin<&mut Session>) -> Result<()>;
        /// Counts the requests for resume data or to delete files that haven't been answered.
        fn pending_requests(&self) -> usize;
        /// Stops all transfers without marking the torrents as paused.
        fn suspend(self: Pin<&mut Session>) -> Result<()>;
        /// Returns what arrived since the last call, without waiting.
        fn take_updates(self: Pin<&mut Session>) -> Result<Updates>;
    }
}

// SAFETY: a session isn't tied to the thread that made it, and the engine's thread is the only
// one that uses it.
unsafe impl Send for ffi::Session {}

/// Crashes inside the C++ code, by using a session that isn't there.
#[cfg(test)]
pub fn crash() {
    // SAFETY: there is none. Only processes that are meant to crash call this.
    let session = unsafe { cxx::UniquePtr::from_raw(std::ptr::without_provenance_mut(64)) };
    let session: std::mem::ManuallyDrop<cxx::UniquePtr<ffi::Session>> =
        std::mem::ManuallyDrop::new(session);
    std::hint::black_box(session.pending_requests());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn links_the_supported_libtorrent_line() {
        let version = libtorrent_version();
        assert!(version.starts_with("2.0."), "linked libtorrent {version}");
    }

    #[test]
    fn reads_both_kinds_of_info_hash() {
        let v1 =
            parse_magnet_link(&format!("magnet:?xt=urn:btih:{}", "ab".repeat(20)), "/").unwrap();
        assert_eq!(v1.info_hash_v1, [0xab; 20]);
        assert_eq!(v1.info_hash_v2, [0_u8; 0]);

        let link = format!("magnet:?xt=urn:btmh:1220{}&dn=Some%20name", "cd".repeat(32));
        let v2 = parse_magnet_link(&link, "/").unwrap();
        assert_eq!(v2.info_hash_v1, [0_u8; 0]);
        assert_eq!(v2.info_hash_v2, [0xcd; 32]);
        assert_eq!(v2.name, "Some name");
    }

    #[test]
    fn shows_new_priorities_before_the_disk_applies_them() {
        // Enough files to keep the disk busy until the details are read.
        const FILES: i32 = 500;
        let root = tempfile::TempDir::new().unwrap();
        let mut file = b"d4:infod5:filesl".to_vec();
        for index in 0..FILES {
            let name = index.to_string();
            file.extend(format!("d6:lengthi16384e4:pathl{}:{name}ee", name.len()).bytes());
        }
        let hashes = vec![1; 20 * usize::try_from(FILES).unwrap()];
        let info = format!(
            "e4:name6:season12:piece lengthi16384e6:pieces{}:",
            hashes.len()
        );
        file.extend(info.bytes());
        file.extend(hashes);
        file.extend(b"ee");
        let torrent = parse_torrent_file(&file, root.path().to_str().unwrap(), &[]).unwrap();
        let mut session = ffi::new_session(&ffi::SessionOptions {
            listen: "127.0.0.1:0".into(),
            dht_nodes: String::new(),
            use_local_network: false,
        })
        .unwrap();
        session.pin_mut().add(1, &torrent.resume_data).unwrap();
        // Before the check, priorities don't go through the disk.
        let deadline = Instant::now() + Duration::from_secs(30);
        while !session
            .pin_mut()
            .take_updates()
            .unwrap()
            .events
            .iter()
            .any(|event| event.kind == EventKind::Checked)
        {
            assert!(Instant::now() < deadline, "timed out waiting for the check");
            thread::sleep(Duration::from_millis(10));
        }

        // Many times, because the disk is sometimes faster than the next call.
        let all: Vec<_> = (0..FILES).collect();
        for priority in [0, 4].repeat(10) {
            session
                .pin_mut()
                .set_file_priority(1, &all, priority)
                .unwrap();
            let details = session.details(&[1]).unwrap();
            assert_eq!(details[0].files.len(), all.len());
            for file in &details[0].files {
                assert_eq!(file.priority, priority, "file {}", file.info.index);
            }
        }

        // Closing would wait for changes that are never confirmed.
        while session.pending_requests() > 0 {
            assert!(Instant::now() < deadline, "timed out waiting for the disk");
            session.pin_mut().take_updates().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        let details = session.details(&[1]).unwrap();
        assert!(details[0].files.iter().all(|file| file.priority == 4));
    }
}
