//! Wrapper around the libtorrent C++ library.
//!
//! This is the only module allowed to contain C++ or `unsafe`. It must not use any other
//! module of this package, so that it can be split into its own package later. CI checks this.
#![allow(unsafe_code)]

mod engine;

pub use cxx::Exception as Error;
pub use engine::{Command, Config, Engine};
pub use ffi::{
    ParsedTorrent, Problem, ProblemKind, ResumeData, State, TorrentStatus, Updates,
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
        DeleteFiles,
        Listen,
        /// libtorrent failed in a way it can't recover from. Transfers have stopped.
        Engine,
    }

    #[derive(Debug)]
    struct Problem {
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
    }

    unsafe extern "C++" {
        include!("rbittorrent/src/libtorrent/shim.h");

        type Session;

        /// Returns the version of the linked libtorrent, such as `2.0.16.0`.
        fn libtorrent_version() -> String;
        /// Reads the contents of a `.torrent` file. `folder` is where its files will go.
        fn parse_torrent_file(file: &[u8], folder: &str) -> Result<ParsedTorrent>;
        /// Reads a magnet link. `folder` is where its files will go.
        fn parse_magnet_link(link: &str, folder: &str) -> Result<ParsedTorrent>;

        fn new_session(options: &SessionOptions) -> Result<UniquePtr<Session>>;
        fn add(self: Pin<&mut Session>, id: i64, resume_data: &[u8]) -> Result<()>;
        // These ignore torrents that don't exist.
        fn pause(self: Pin<&mut Session>, id: i64) -> Result<()>;
        fn resume(self: Pin<&mut Session>, id: i64) -> Result<()>;
        fn remove(self: Pin<&mut Session>, id: i64, delete_files: bool) -> Result<()>;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
