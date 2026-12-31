//! Phase 0 spike of the libtorrent wrapper. Must not use any other module of this package.

#[cxx::bridge(namespace = "rbt")]
mod ffi {
    unsafe extern "C++" {
        include!("rbittorrent/src/libtorrent/shim.h");

        type Client;

        fn library_version() -> String;
        fn make_torrent(file: &str) -> Result<Vec<u8>>;
        /// Opens a loopback-only session that refuses unencrypted peers.
        fn new_client() -> Result<UniquePtr<Client>>;
        fn add(self: Pin<&mut Client>, torrent: &[u8], dir: &str, download_limit: i32) -> Result<()>;
        fn connect(self: Pin<&mut Client>, port: u16) -> Result<()>;
        fn port(&self) -> u16;
        fn is_seeding(&self) -> bool;
        fn piece_count(&self) -> i32;
        fn pieces_done(&self) -> i32;
        fn have_piece(&self, piece: i32) -> bool;
        fn prioritise_now(self: Pin<&mut Client>, piece: i32) -> Result<()>;
        fn encrypted_peers(&self) -> i32;
        fn set_i2p_router(self: Pin<&mut Client>, host: &str, port: i32) -> Result<()>;
        fn i2p_router(&self) -> String;
    }
}

pub use ffi::*;
