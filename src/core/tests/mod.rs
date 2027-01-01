//! Transfers between real clients over loopback, with a small tracker to introduce them.

pub mod support;

use super::{
    AddOptions, Downloads, Draft, LabelKind, News, Priority, Settings, Theme, report::logged,
    store::Store,
};
use crate::libtorrent::{ParsedTorrent, State, TorrentStatus, TrackerState, parse_torrent_file};
use anyhow::Result;
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    fs,
    net::UdpSocket,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use support::{PIECE_SIZE, Torrent, Tracker, config, content, wait_for};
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
        let downloads = Downloads::start(&root.join("torrents.db"), &config(), |news| {
            assert_eq!(news, News::Changed, "unexpected problem");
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

    /// Like `seed`, for a torrent from `Torrent::folder`.
    fn seed_folder(root: &Path, torrent: &Torrent, data: &[u8], tracker: &Tracker) -> Self {
        let client = Self::open(root);
        let folder = client.folder.join(&torrent.name);
        fs::create_dir(&folder).unwrap();
        for (file, piece) in data.chunks(PIECE_SIZE).enumerate() {
            fs::write(folder.join(file.to_string()), piece).unwrap();
        }
        client.add(torrent);
        wait_for("the seeder to announce itself", || tracker.peers() > 0);
        client
    }

    /// Waits for the engine's file list and returns the priorities in it.
    fn priorities(&self, id: i64) -> Vec<Priority> {
        self.downloads.watch(Vec::new()).unwrap();
        self.downloads.watch(vec![id]).unwrap();
        wait_for("the file list", || {
            self.downloads
                .details(id)
                .is_some_and(|details| !details.files.is_empty())
        });
        let details = self.downloads.details(id).unwrap();
        details
            .files
            .iter()
            .map(|file| Priority::from_level(file.priority))
            .collect()
    }

    fn add(&self, torrent: &Torrent) -> i64 {
        let file = self.folder.join("added.torrent");
        fs::write(&file, &torrent.file).unwrap();
        add(&self.downloads, file.to_str().unwrap(), &self.folder).unwrap()
    }

    fn only(&self) -> TorrentStatus {
        let mut torrents = self.downloads.torrents();
        assert_eq!(torrents.len(), 1);
        torrents.remove(0).status
    }

    fn wait_until_complete(&self) {
        wait_for("the download", || self.only().state == State::Seeding);
    }

    fn downloaded(&self, torrent: &Torrent) -> Vec<u8> {
        fs::read(self.folder.join(&torrent.name)).unwrap()
    }
}

/// Adds a torrent without choosing anything.
fn add(downloads: &Downloads, source: &str, folder: &Path) -> Result<i64> {
    let options = AddOptions {
        folder,
        priorities: &BTreeMap::new(),
        category: None,
        tags: &[],
    };
    downloads.add(&Draft::read(source)?, &options)
}

#[test]
fn logs_what_the_user_does_without_private_details() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let tracker = "http://127.0.0.1:1/5ecre7passkey5ecre7/announce";
    let torrent = Torrent::new("Secret film.mkv", &content(1), tracker, false);
    let mut settings = client.downloads.settings();
    settings.theme = Theme::Grey;
    settings.folder = root.path().join("Secret folder");

    let log = logged(&root.path().join("logs"), || {
        let id = client.add(&torrent);
        // Twice is an error.
        add(&client.downloads, &torrent.magnet(tracker), &client.folder).unwrap_err();
        client.downloads.pause(id).unwrap();
        client.downloads.resume(id).unwrap();
        client.downloads.save_settings(settings).unwrap();
        client.downloads.remove(id, true).unwrap();
    });

    let lines: Vec<_> = log
        .lines()
        .map(|line| line.split_once(' ').unwrap().1)
        .collect();
    assert_eq!(
        lines,
        [
            "INFO Torrent 1 added",
            "ERROR We couldn't add a torrent: You already added this torrent.",
            "INFO Torrent 1: pause",
            "INFO Torrent 1: resume",
            "INFO Changed the theme to grey",
            "INFO Changed the download folder",
            "INFO Torrent 1 removed with its files",
        ]
    );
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
fn logs_that_a_download_finished_only_once() {
    const FINISHED: &str = "Finished downloading";
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("once.bin", &data, &tracker.url(), false);
    let has = |client: &Client, id, text: &str| {
        let log = client.downloads.log(id);
        log.iter().any(|entry| entry.text == text)
    };
    let _seeder = Client::seed(seeder.path(), &torrent, &data, &tracker);

    let client = Client::open(leecher.path());
    let id = client.add(&torrent);
    wait_for("the download", || has(&client, id, FINISHED));
    drop(client);

    // Nothing is left to download after a restart.
    let client = Client::open(leecher.path());
    wait_for("the check", || has(&client, id, "Checked the files"));
    client.wait_until_complete();
    assert!(!has(&client, id, FINISHED));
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
    add(
        &client.downloads,
        &torrent.magnet(&tracker.url()),
        &client.folder,
    )
    .unwrap();
    client.wait_until_complete();
    assert_eq!(client.downloaded(&torrent), data);

    drop(client);
    let client = Client::open(leecher.path());
    client.wait_until_complete();
    assert_eq!(client.only().name, "magnet.bin");
}

#[test]
fn downloads_only_the_files_a_magnet_link_selects() {
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(3);
    let torrent = Torrent::folder("season", &data, &tracker.url());
    let _seeder = Client::seed_folder(seeder.path(), &torrent, &data, &tracker);

    let client = Client::open(leecher.path());
    let link = torrent.magnet(&tracker.url()) + "&so=0";
    add(&client.downloads, &link, &client.folder).unwrap();
    client.wait_until_complete();

    assert_eq!(client.only().wanted, i64::try_from(PIECE_SIZE).unwrap());
    let first = fs::read(client.folder.join("season/0")).unwrap();
    assert_eq!(first, data[..PIECE_SIZE]);
}

#[test]
fn downloads_again_after_a_restart_if_it_could_not_write() {
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("full.bin", &data, &tracker.url(), false);
    let _seeder = Client::seed(seeder.path(), &torrent, &data, &tracker);

    // libtorrent saves this mode after a full disk.
    let mut parsed =
        parse_torrent_file(&torrent.file, leecher.path().to_str().unwrap(), &[]).unwrap();
    let mode = b"11:upload_modei0e";
    let start = parsed
        .resume_data
        .windows(mode.len())
        .position(|bytes| bytes == mode)
        .unwrap();
    parsed.resume_data[start + mode.len() - 2] = b'1';
    let mut store = Store::open(&leecher.path().join("torrents.db")).unwrap();
    store.insert(&parsed, None, &[]).unwrap();
    drop(store);

    let client = Client::open(leecher.path());
    client.wait_until_complete();
}

#[cfg(unix)]
#[test]
fn logs_only_once_that_it_cannot_write() {
    use std::os::unix::fs::PermissionsExt;

    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("blocked.bin", &data, &tracker.url(), false);
    let client = Client::open(leecher.path());
    let id = client.add(&torrent);
    let count = |start: &str| {
        let log = client.downloads.log(id);
        log.iter().filter(|it| it.text.starts_with(start)).count()
    };
    wait_for("the check", || count("Checked the files") == 1);

    // libtorrent handles this like a full disk: the torrent goes on, and every block fails.
    fs::set_permissions(&client.folder, fs::Permissions::from_mode(0o500)).unwrap();
    let _seeder = Client::seed(seeder.path(), &torrent, &data, &tracker);
    wait_for("the problem", || count("Stopped: ") > 0);
    // The other blocks fail right after the first.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count("Stopped: "), 1, "{:?}", client.downloads.log(id));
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
fn shows_peers_as_they_join_and_leave() {
    let (half, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(PIECES);
    let torrent = Torrent::new("shown.bin", &data, &tracker.url(), false);
    // Two complete clients would hang up on each other, so this one only has half.
    let mut first_half = data.clone();
    first_half[data.len() / 2..].fill(0);
    let seeder = Client::seed(half.path(), &torrent, &first_half, &tracker);

    let client = Client::open(leecher.path());
    let id = client.add(&torrent);
    client.downloads.watch(vec![id]).unwrap();
    let details = || client.downloads.details(id);
    wait_for("the peer's progress", || {
        details().is_some_and(
            |details| matches!(&details.peers[..], [peer] if (peer.progress - 0.5).abs() < 0.01),
        )
    });
    wait_for("the engine to count the peer", || client.only().peers == 1);

    let shown = details().unwrap();
    assert!(shown.peers[0].address.starts_with("127.0.0.1:"));
    assert!(shown.peers[0].client.contains("libtorrent"), "{shown:?}");
    assert_eq!(shown.info_hash_v1, torrent.info_hash);
    assert_eq!(shown.size, i64::try_from(data.len()).unwrap());
    assert_eq!(shown.files[0].info.path, "shown.bin");
    assert_eq!(Path::new(&shown.folder), client.folder);
    assert_eq!(shown.trackers[0].url, tracker.url());
    assert_eq!(shown.trackers[0].state, TrackerState::Working);

    drop(seeder);
    wait_for("the peer to leave", || {
        details().is_some_and(|details| details.peers.is_empty())
    });
}

#[test]
fn fetches_details_only_for_watched_torrents() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let tracker = "http://127.0.0.1:1/announce";
    let watched = client.add(&Torrent::new("a.bin", &content(1), tracker, false));
    let other = client.add(&Torrent::new("b.bin", &content(2), tracker, false));

    client.downloads.watch(vec![watched]).unwrap();
    wait_for("the details", || {
        client.downloads.details(watched).is_some()
    });
    assert!(client.downloads.details(other).is_none());

    client.downloads.watch(vec![other]).unwrap();
    assert!(client.downloads.details(watched).is_none());
    wait_for("the details", || client.downloads.details(other).is_some());
    assert!(client.downloads.details(watched).is_none());
}

#[test]
fn reports_a_tracker_that_fails() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let tracker = "http://127.0.0.1:1/announce";
    let id = client.add(&Torrent::new("a.bin", &content(1), tracker, false));
    client.downloads.watch(vec![id]).unwrap();

    wait_for("the tracker to fail", || {
        client.downloads.details(id).is_some_and(|details| {
            let tracker = &details.trackers[0];
            tracker.state == TrackerState::Failed && !tracker.message.is_empty()
        })
    });

    let log = client.downloads.log(id);
    assert_eq!(log[0].text, "Added");
    let expected = format!("Tracker {tracker} isn't working");
    assert!(
        log.iter().any(|entry| entry.text.starts_with(&expected)),
        "{log:?}"
    );
}

#[test]
fn logs_that_a_torrent_was_added_before_anything_else() {
    const TORRENTS: usize = 50;
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let tracker = "http://127.0.0.1:1/announce";
    let data = content(1);

    std::thread::scope(|scope| {
        let adding = scope.spawn(|| {
            for number in 0..TORRENTS {
                client.add(&Torrent::new(&number.to_string(), &data, tracker, false));
            }
        });
        // Looks all the time, to catch a torrent that is in the list before its first entry.
        while !adding.is_finished() {
            for torrent in client.downloads.torrents() {
                let log = client.downloads.log(torrent.status.id);
                assert_eq!(log.first().map(|entry| &*entry.text), Some("Added"));
            }
        }
    });

    assert_eq!(client.downloads.torrents().len(), TORRENTS);
}

#[test]
fn keeps_file_priorities_after_a_restart() {
    let (seeder, leecher) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(3);
    let torrent = Torrent::folder("season", &data, &tracker.url());
    let _seeder = Client::seed_folder(seeder.path(), &torrent, &data, &tracker);

    let client = Client::open(leecher.path());
    let source = client.folder.join("added.torrent");
    fs::write(&source, &torrent.file).unwrap();
    let draft = Draft::read(source.to_str().unwrap()).unwrap();
    let paths: Vec<_> = draft
        .files()
        .unwrap()
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(paths, ["season/0", "season/1", "season/2"]);
    let options = AddOptions {
        folder: &client.folder,
        priorities: &BTreeMap::from([(0, Priority::Skip), (1, Priority::High)]),
        category: None,
        tags: &[],
    };
    let id = client.downloads.add(&draft, &options).unwrap();
    client.wait_until_complete();
    assert!(!client.folder.join("season/0").exists());
    assert_eq!(
        client.priorities(id),
        [Priority::Skip, Priority::High, Priority::Normal]
    );

    let set = |files, priority| client.downloads.set_file_priority(id, files, priority);
    set(vec![1, 2], Priority::Skip).unwrap();
    set(vec![0], Priority::Low).unwrap();
    drop(client);

    let client = Client::open(leecher.path());
    assert_eq!(
        client.priorities(id),
        [Priority::Low, Priority::Skip, Priority::Skip]
    );
    // Complete clients hang up on each other, so only the restart connects them again quickly.
    wait_for("the first file", || {
        fs::read(client.folder.join("season/0")).is_ok_and(|file| file == data[..PIECE_SIZE])
    });
}

#[test]
fn keeps_labels_and_settings_after_a_restart() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let downloads = &client.downloads;
    let films = downloads
        .create_label(LabelKind::Category, " Films ")
        .unwrap();
    let series = downloads
        .create_label(LabelKind::Category, "Series")
        .unwrap();
    let new = downloads.create_label(LabelKind::Tag, "new").unwrap();
    let tracker = "http://127.0.0.1:1/announce";
    let id = client.add(&Torrent::new("a.bin", &content(1), tracker, false));
    downloads.set_category(id, Some(films)).unwrap();
    downloads.set_category(id, Some(series)).unwrap();
    downloads.set_tag(id, new, true).unwrap();
    downloads
        .rename_label(LabelKind::Tag, new, "Newest")
        .unwrap();
    let settings = Settings {
        theme: Theme::Grey,
        folder: root.path().join("elsewhere"),
    };
    downloads.save_settings(settings.clone()).unwrap();
    let labels = downloads.labels();
    drop(client);

    let client = Client::open(root.path());
    let downloads = &client.downloads;
    assert_eq!(downloads.settings(), settings);
    assert_eq!(downloads.labels(), labels);
    assert_eq!(labels.name(LabelKind::Category, films), Some("Films"));
    assert_eq!(labels.name(LabelKind::Tag, new), Some("Newest"));
    let torrent = &downloads.torrents()[0];
    assert_eq!(
        (torrent.category, &torrent.tags[..]),
        (Some(series), &[new][..])
    );

    downloads.delete_label(LabelKind::Category, series).unwrap();
    downloads.delete_label(LabelKind::Tag, new).unwrap();
    let torrent = &downloads.torrents()[0];
    assert_eq!((torrent.category, torrent.tags.len()), (None, 0));
}

#[test]
fn refuses_a_label_without_a_name() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());

    let error = client
        .downloads
        .create_label(LabelKind::Tag, "  ")
        .unwrap_err();

    assert_eq!(error.to_string(), "Enter a name for the tag.");
}

#[test]
fn changes_nothing_after_closing() {
    let root = TempDir::new().unwrap();
    let client = Client::open(root.path());
    let tracker = "http://127.0.0.1:1/announce";
    let id = client.add(&Torrent::new("a.bin", &content(1), tracker, false));

    client.downloads.close();
    client.downloads.close();

    let error = client.downloads.pause(id).unwrap_err().to_string();
    assert!(
        error.starts_with("The download engine has stopped"),
        "{error}"
    );

    // A torrent that couldn't be added doesn't stay in the list.
    let source = root.path().join("late.torrent");
    let late = Torrent::new("late.bin", &content(2), tracker, false);
    fs::write(&source, &late.file).unwrap();
    add(&client.downloads, source.to_str().unwrap(), root.path()).unwrap_err();
    assert_eq!(client.only().id, id);
    assert_eq!(client.downloads.saved_resume_data().len(), 1);

    let error = client.downloads.remove(id, true).unwrap_err().to_string();
    assert!(error.contains("couldn't delete its files"), "{error}");
}

/// Opens a client and collects the problems it reports.
fn open_with_problems(root: &Path) -> (Downloads, Arc<Mutex<Vec<String>>>) {
    let problems = Arc::new(Mutex::new(Vec::new()));
    let reported = Arc::clone(&problems);
    let downloads = Downloads::start(&root.join("torrents.db"), &config(), move |news| {
        if let News::Problem(problem) = news {
            reported.lock().push(problem);
        }
    })
    .unwrap();
    (downloads, problems)
}

#[test]
fn deletes_a_magnet_link_without_details_quietly() {
    let root = TempDir::new().unwrap();
    let tracker = "http://127.0.0.1:1/announce";
    let torrent = Torrent::new("unknown.bin", &content(1), tracker, false);
    let (downloads, problems) = open_with_problems(root.path());

    let id = add(&downloads, &torrent.magnet(tracker), root.path()).unwrap();
    downloads.remove(id, true).unwrap();
    drop(downloads);

    assert_eq!(*problems.lock(), [""; 0]);
}

#[test]
fn reports_files_it_cannot_delete_while_closing() {
    let root = TempDir::new().unwrap();
    let data = content(1);
    let torrent = Torrent::new("stuck.bin", &data, "http://127.0.0.1:1/announce", false);
    let source = root.path().join("added.torrent");
    let file = root.path().join(&torrent.name);
    fs::write(&source, &torrent.file).unwrap();
    fs::write(&file, &data).unwrap();
    let (downloads, problems) = open_with_problems(root.path());
    let id = add(&downloads, source.to_str().unwrap(), root.path()).unwrap();
    wait_for("the check", || {
        downloads.torrents()[0].status.state == State::Seeding
    });

    // A folder with something in it can't be deleted like a file.
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    fs::write(file.join("other"), "").unwrap();
    downloads.remove(id, true).unwrap();
    drop(downloads);

    let problems = problems.lock();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with("We couldn't delete the files of stuck.bin"),
        "{problems:?}"
    );
}

#[test]
fn reports_priorities_it_cannot_set_and_closes_quickly() {
    let root = TempDir::new().unwrap();
    let data = content(2);
    let torrent = Torrent::folder("season", &data, "http://127.0.0.1:1/announce");
    let source = root.path().join("added.torrent");
    fs::write(&source, &torrent.file).unwrap();
    let folder = root.path().join("season");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("1"), &data[PIECE_SIZE..]).unwrap();
    let (downloads, problems) = open_with_problems(root.path());
    let options = AddOptions {
        folder: root.path(),
        priorities: &BTreeMap::from([(0, Priority::Skip)]),
        category: None,
        tags: &[],
    };
    let draft = Draft::read(source.to_str().unwrap()).unwrap();
    let id = downloads.add(&draft, &options).unwrap();
    wait_for("the check", || {
        downloads.torrents()[0].status.state == State::Seeding
    });

    // A folder can't be opened as the file that the torrent needs now.
    fs::create_dir(folder.join("0")).unwrap();
    downloads
        .set_file_priority(id, vec![0], Priority::Normal)
        .unwrap();
    wait_for("the problem", || !problems.lock().is_empty());
    assert!(
        problems.lock()[0].starts_with("We couldn't change the file priorities of season"),
        "{problems:?}"
    );

    // libtorrent reports the file and then the torrent, which is the same event to the user.
    let stops = || {
        let log = downloads.log(id);
        log.iter()
            .filter(|it| it.text.starts_with("Stopped: "))
            .count()
    };
    assert_eq!(stops(), 1, "{:?}", downloads.log(id));

    // The same problem is news again once the user tried to continue.
    downloads.resume(id).unwrap();
    for priority in [Priority::Skip, Priority::Normal] {
        downloads.set_file_priority(id, vec![0], priority).unwrap();
    }
    wait_for("the problem again", || stops() > 1);
    assert_eq!(stops(), 2, "{:?}", downloads.log(id));

    // Closing would wait 10 seconds for an answer that never comes.
    let start = Instant::now();
    drop(downloads);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn shows_why_a_saved_torrent_cannot_start() {
    let root = TempDir::new().unwrap();
    let mut store = Store::open(&root.path().join("torrents.db")).unwrap();
    store
        .insert(
            &ParsedTorrent {
                name: "damaged".into(),
                info_hash_v1: vec![1; 20],
                info_hash_v2: Vec::new(),
                resume_data: b"damaged".to_vec(),
                files: Vec::new(),
            },
            None,
            &[],
        )
        .unwrap();
    drop(store);

    let (downloads, problems) = open_with_problems(root.path());
    wait_for("the problem", || !problems.lock().is_empty());

    assert!(problems.lock()[0].starts_with("We couldn't start damaged"));
    let status = downloads.torrents().remove(0).status;
    assert_ne!(status.error, "");

    // Resuming can't help, so it explains the problem again.
    downloads.resume(status.id).unwrap();
    wait_for("the same problem", || problems.lock().len() == 2);
    let repeated = problems.lock().clone();
    assert_eq!(repeated[0], repeated[1]);

    // The engine doesn't know where its files are, so the user has to delete them.
    downloads.remove(status.id, true).unwrap();
    wait_for("the last problem", || problems.lock().len() == 3);
    assert!(problems.lock()[2].starts_with("We couldn't delete the files of damaged"));
}

#[test]
fn refuses_the_same_torrent_twice() {
    let root = TempDir::new().unwrap();
    let tracker = "http://127.0.0.1:1/announce";
    let torrent = Torrent::new("twice.bin", &content(1), tracker, false);
    let client = Client::open(root.path());
    client.add(&torrent);

    let error = add(&client.downloads, &torrent.magnet(tracker), &client.folder).unwrap_err();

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
        let error = add(&client.downloads, source, &client.folder).unwrap_err();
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
        add(&downloads, file.to_str().unwrap(), root.path()).unwrap();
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
    add(&client.downloads, source.to_str().unwrap(), &client.folder).unwrap();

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
