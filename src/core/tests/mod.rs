//! Transfers between real clients over loopback, with a small tracker to introduce them.

mod support;

use super::Downloads;
use crate::libtorrent::{State, TorrentStatus};
use std::{
    fs,
    net::UdpSocket,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    time::Duration,
};
use support::{Torrent, Tracker, config, content, wait_for};
use tempfile::TempDir;

const PIECES: usize = 16;
const KILL_FOLDER: &str = "RBITTORRENT_TEST_KILL_FOLDER";

/// One client with its own database and download folder.
struct Client {
    downloads: Downloads,
    folder: PathBuf,
}

impl Client {
    fn open(root: &Path) -> Self {
        let folder = root.join("files");
        fs::create_dir_all(&folder).unwrap();
        let downloads = Downloads::start(&root.join("torrents.db"), &config(), |problem| {
            panic!("unexpected problem: {problem}")
        })
        .unwrap();
        Self { downloads, folder }
    }

    /// Opens a client that already has `data` on disk, and waits until it offers it to others.
    fn seed(root: &Path, torrent: &Torrent, data: &[u8], tracker: &Tracker) -> Self {
        let client = Self::open(root);
        fs::write(client.folder.join(&torrent.name), data).unwrap();
        client.add(torrent);
        wait_for("the seeder to announce itself", || tracker.peers() > 0);
        client
    }

    fn add(&self, torrent: &Torrent) -> i64 {
        let file = self.folder.join("added.torrent");
        fs::write(&file, &torrent.file).unwrap();
        self.downloads
            .add(file.to_str().unwrap(), &self.folder)
            .unwrap()
    }

    fn only(&self) -> TorrentStatus {
        let mut torrents = self.downloads.torrents();
        assert_eq!(torrents.len(), 1);
        torrents.remove(0)
    }

    fn wait_until_complete(&self) {
        wait_for("the download", || self.only().state == State::Seeding);
    }

    fn downloaded(&self, torrent: &Torrent) -> Vec<u8> {
        fs::read(self.folder.join(&torrent.name)).unwrap()
    }
}

#[test]
fn downloads_a_torrent_file() {
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("video.bin", &data, &tracker.url(), false);
    let _seeder = Client::seed(seeder.path(), &torrent, &data, &tracker);

    let client = Client::open(leecher.path());
    client.add(&torrent);
    client.wait_until_complete();

    assert_eq!(client.downloaded(&torrent), data);
}

#[test]
fn downloads_a_private_torrent() {
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("private.bin", &data, &tracker.url(), true);
    let _seeder = Client::seed(seeder.path(), &torrent, &data, &tracker);

    let client = Client::open(leecher.path());
    client.add(&torrent);
    client.wait_until_complete();

    assert_eq!(client.downloaded(&torrent), data);
}

#[test]
fn downloads_a_magnet_link_and_keeps_it_after_a_restart() {
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("magnet.bin", &data, &tracker.url(), false);
    let _seeder = Client::seed(seeder.path(), &torrent, &data, &tracker);

    let client = Client::open(leecher.path());
    client
        .downloads
        .add(&torrent.magnet(&tracker.url()), &client.folder)
        .unwrap();
    client.wait_until_complete();
    assert_eq!(client.downloaded(&torrent), data);

    drop(client);
    let client = Client::open(leecher.path());
    client.wait_until_complete();
    assert_eq!(client.only().name, "magnet.bin");
}

#[test]
fn stays_paused_after_a_restart_until_resumed() {
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("paused.bin", &data, &tracker.url(), false);

    let client = Client::open(leecher.path());
    let id = client.add(&torrent);
    client.downloads.pause(id).unwrap();
    wait_for("the pause", || client.only().paused);
    drop(client);

    // The paused client announced nothing since it restarted, so this is the only live peer.
    let _seeder = Client::seed(seeder.path(), &torrent, &data, &tracker);
    let client = Client::open(leecher.path());
    wait_for("the saved state", || {
        client.only().state == State::Downloading
    });
    assert!(client.only().paused);

    client.downloads.resume(id).unwrap();
    client.wait_until_complete();
    assert!(!client.only().paused);
    assert_eq!(client.downloaded(&torrent), data);
}

#[test]
fn removing_keeps_the_files_unless_asked() {
    let root = TempDir::new().unwrap();
    let data = content(PIECES);
    let torrent = Torrent::new("kept.bin", &data, "http://127.0.0.1:1/announce", false);
    let client = Client::open(root.path());
    let file = client.folder.join(&torrent.name);
    fs::write(&file, &data).unwrap();

    let id = client.add(&torrent);
    client.wait_until_complete();
    client.downloads.remove(id, false).unwrap();
    assert!(client.downloads.torrents().is_empty());
    drop(client);
    assert_eq!(fs::read(&file).unwrap(), data);

    let client = Client::open(root.path());
    assert!(client.downloads.torrents().is_empty());
    let id = client.add(&torrent);
    client.wait_until_complete();
    client.downloads.remove(id, true).unwrap();
    wait_for("the files to go", || !file.exists());
}

#[test]
fn refuses_the_same_torrent_twice() {
    let root = TempDir::new().unwrap();
    let tracker = "http://127.0.0.1:1/announce";
    let torrent = Torrent::new("twice.bin", &content(1), tracker, false);
    let client = Client::open(root.path());
    client.add(&torrent);

    let error = client
        .downloads
        .add(&torrent.magnet(tracker), &client.folder)
        .unwrap_err();

    assert_eq!(error.to_string(), "You already added this torrent.");
    assert_eq!(client.downloads.torrents().len(), 1);
}

#[test]
fn explains_what_it_cannot_add() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let broken = root.path().join("broken.torrent");
    fs::write(&broken, "not a torrent").unwrap();

    for (source, start) in [
        (broken.to_str().unwrap(), "This isn't a valid .torrent file"),
        ("magnet:?dn=nothing", "This magnet link isn't valid"),
        ("missing.torrent", "We couldn't open missing.torrent"),
    ] {
        let error = client.downloads.add(source, &client.folder).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.starts_with(start), "{message}");
    }
    assert!(client.downloads.torrents().is_empty());
}

#[test]
fn reports_torrents_that_do_not_exist() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let expected = "There's no torrent 7.";

    assert_eq!(client.downloads.pause(7).unwrap_err().to_string(), expected);
    assert_eq!(
        client.downloads.resume(7).unwrap_err().to_string(),
        expected
    );
    let error = client.downloads.remove(7, true).unwrap_err();
    assert_eq!(error.to_string(), expected);
}

/// The DHT is a public directory. Telling it about a private torrent would expose the torrent.
#[test]
fn keeps_private_torrents_out_of_the_dht() {
    let root = TempDir::new().unwrap();
    let node = UdpSocket::bind("127.0.0.1:0").unwrap();
    node.set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut config = config();
    config.dht_nodes = node.local_addr().unwrap().to_string();
    let downloads = Downloads::start(&root.path().join("torrents.db"), &config, |_| {}).unwrap();

    let tracker = "http://127.0.0.1:1/announce";
    let private = Torrent::new("private.bin", &content(1), tracker, true);
    let public = Torrent::new("public.bin", &content(1), tracker, false);
    // The private one goes first, so its turn has passed once the public one shows up.
    for torrent in [&private, &public] {
        let file = root.path().join(&torrent.name).with_extension("torrent");
        fs::write(&file, &torrent.file).unwrap();
        downloads.add(file.to_str().unwrap(), root.path()).unwrap();
    }

    let mut packet = [0; 2048];
    let asks_about = |torrent: &Torrent, length: usize, packet: &[u8]| {
        packet[..length]
            .windows(torrent.info_hash.len())
            .any(|bytes| bytes == torrent.info_hash)
    };
    loop {
        let length = node
            .recv(&mut packet)
            .expect("the public torrent in the DHT");
        assert!(
            !asks_about(&private, length, &packet),
            "private torrent leaked"
        );
        if asks_about(&public, length, &packet) {
            return;
        }
    }
}

/// Stops the child when the test ends, whether or not it passed.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // Fails only if the child already ended.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn continues_after_a_forced_kill() {
    let (half, full, victim) = (
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    );
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("killed.bin", &data, &tracker.url(), false);
    fs::write(victim.path().join("source.torrent"), &torrent.file).unwrap();

    // This seeder only has the first half, so the download stops there on its own.
    let mut first_half = data.clone();
    first_half[data.len() / 2..].fill(0);
    let seeder = Client::seed(half.path(), &torrent, &first_half, &tracker);

    let mut child = KillOnDrop(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "core::tests::client_to_kill", "--ignored"])
            .env(KILL_FOLDER, victim.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for("the client to save half the download", || {
        assert!(child.0.try_wait().unwrap().is_none(), "the client stopped");
        victim.path().join("half-saved").exists()
    });
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    drop(seeder);
    tracker.forget_peers();

    // Nobody offers the file now, so this half can only come from before the kill.
    let client = Client::open(victim.path());
    wait_for("the saved half", || {
        client.only().done == i64::try_from(data.len() / 2).unwrap()
    });
    drop(client);

    let _seeder = Client::seed(full.path(), &torrent, &data, &tracker);
    let client = Client::open(victim.path());
    client.wait_until_complete();
    assert_eq!(client.downloaded(&torrent), data);
}

/// Runs in its own process, which `continues_after_a_forced_kill` kills.
#[test]
#[ignore = "started by continues_after_a_forced_kill"]
fn client_to_kill() {
    let Some(root) = std::env::var_os(KILL_FOLDER).map(PathBuf::from) else {
        return;
    };
    let client = Client::open(&root);
    let source = root.join("source.torrent");
    client
        .downloads
        .add(source.to_str().unwrap(), &client.folder)
        .unwrap();

    // Resume data holds one byte per piece: 1 if we have it, 0 if not.
    let mut half = format!("6:pieces{PIECES}:").into_bytes();
    half.extend([1; PIECES / 2]);
    half.extend([0; PIECES / 2]);
    wait_for("half the download in the database", || {
        let saved = client.downloads.saved_resume_data();
        saved[0].windows(half.len()).any(|bytes| bytes == half)
    });
    fs::write(root.join("half-saved"), "").unwrap();
    loop {
        std::thread::park();
    }
}
