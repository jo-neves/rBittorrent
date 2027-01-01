//! Uses the real window, with real torrents that stay on this computer.

use super::*;
use crate::core::{
    AddOptions, Draft, LabelKind, Theme,
    tests::support::{PIECE_SIZE, Torrent, Tracker, config, content},
};
use gpui_kit::{
    AnyWindowHandle, Entity, MouseButton, TestAppContext, WindowAppearance,
    component::{Theme as ActiveTheme, WindowExt},
    test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt},
};
use std::{
    collections::BTreeMap,
    env, fs,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

/// Nothing answers here, so torrents with this tracker stay alone.
const NO_TRACKER: &str = "http://127.0.0.1:1/announce";
const NO_WINDOW_FOLDER: &str = "RBITTORRENT_TEST_NO_WINDOW_FOLDER";

/// The open app.
struct Ui<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    main: Entity<MainWindow>,
    downloads: Arc<Downloads>,
}

impl<'a> Ui<'a> {
    /// Opens the app with the torrents and settings in `root`, which also gets the downloads.
    async fn open(root: &Path, cx: &'a mut TestAppContext) -> Self {
        // The engine has its own threads, which GPUI's test clock doesn't know.
        cx.executor().allow_parking();
        let (inbox, on_news) = inbox();
        let downloads = Downloads::start(&root.join("torrents.db"), &config(), on_news).unwrap();
        let mut settings = downloads.settings();
        root.clone_into(&mut settings.folder);
        downloads.save_settings(settings).unwrap();
        let downloads = Arc::new(downloads);
        let for_library = Arc::clone(&downloads);
        let reporter = Arc::new(Reporter::open(root, "test versions".into()));
        let (window, main) = cx
            .update(|cx| {
                if !cx.has_global::<ActiveTheme>() {
                    gpui_kit::init(cx);
                    theme::load(cx);
                }
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    let library = Library::open(for_library, inbox, Jobs::default(), window, cx);
                    cx.new(|cx| MainWindow::new(library, reporter, window, cx))
                })
            })
            .await
            .unwrap();
        Self {
            cx,
            window,
            main,
            downloads,
        }
    }

    /// Does something in the window, after drawing its current state.
    fn act<T>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> T) -> T {
        self.cx.run_until_parked();
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap();
        self.cx.run_until_parked();
        result
    }

    /// Waits in real time, because the engine works in real time.
    fn wait_for(&mut self, what: &str, mut ready: impl FnMut(&mut Window, &mut App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.act(&mut ready) {
            if Instant::now() > deadline {
                let labels = self.act(|window, _| {
                    let elements = window.elements();
                    elements
                        .iter()
                        .filter_map(|element| element.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                });
                panic!("timed out waiting for {what}. The window shows: {labels:?}");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_label(&mut self, label: &str) {
        self.wait_for(label, |window, _| {
            !window.find_all_by_label(label).is_empty()
        });
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        self.act(|window, cx| window.click(id, cx));
    }

    /// Clicks an element by the name that screen readers use.
    fn click_label(&mut self, label: &str) {
        self.wait_for_label(label);
        self.act(|window, cx| click_element(&window.find_by_label(label), window, cx));
    }

    fn open_tab(&mut self, name: &str) {
        self.act(|window, cx| {
            let tabs = window.find_all_by_role(Role::Tab);
            let tab = tabs.iter().find(|tab| tab.label() == Some(name)).unwrap();
            click_element(tab, window, cx);
        });
    }

    /// Opens a menu and picks one of its items.
    fn pick(&mut self, menu: &str, item: &str) {
        self.click_label(menu);
        self.click_label(item);
    }

    fn type_text(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
    }

    /// Waits until all dialogs are closed.
    fn wait_for_no_dialog(&mut self) {
        self.wait_for("the dialog to close", |window, cx| {
            !window.has_active_dialog(cx)
        });
    }

    /// Adds a torrent without using the window, and waits until it is in the list.
    fn add(&mut self, root: &Path, torrent: &Torrent) -> i64 {
        let id = add(&self.downloads, root, torrent);
        self.wait_for_label(&format!("Show details of {}", torrent.name));
        id
    }

    fn create_label(&mut self, kind: LabelKind, name: &str) {
        self.click(match kind {
            LabelKind::Category => "new-category",
            LabelKind::Tag => "new-tag",
        });
        self.type_text(name);
        self.click("save-label");
        self.wait_for_no_dialog();
    }

    fn change_system_theme(&mut self, appearance: WindowAppearance) {
        let main = self.main.clone();
        self.act(|window, cx| {
            main.update(cx, |main, cx| main.follow_system(appearance, window, cx));
        });
    }

    fn is_dark(&mut self) -> bool {
        self.act(|_, cx| ActiveTheme::global(cx).is_dark())
    }
}

fn click_element(element: &ElementSnapshot, window: &mut Window, cx: &mut App) {
    let position = element.bounds().center();
    window.pointer_move(position, None, cx);
    window.pointer_down(position, MouseButton::Left, cx);
    window.pointer_up(position, MouseButton::Left, cx);
}

/// Writes a `.torrent` file and returns its path.
fn save(root: &Path, torrent: &Torrent) -> PathBuf {
    let file = root.join(&torrent.name).with_extension("torrent");
    fs::write(&file, &torrent.file).unwrap();
    file
}

/// Adds a torrent that downloads to `root`.
fn add(downloads: &Downloads, root: &Path, torrent: &Torrent) -> i64 {
    let file = save(root, torrent);
    let options = AddOptions {
        folder: root,
        priorities: &BTreeMap::new(),
        category: None,
        tags: &[],
    };
    downloads
        .add(&Draft::read(file.to_str().unwrap()).unwrap(), &options)
        .unwrap()
}

fn film() -> Torrent {
    Torrent::new("film.bin", &content(1), NO_TRACKER, false)
}

fn song() -> Torrent {
    Torrent::new("song.bin", &content(2), NO_TRACKER, false)
}

/// GPUI's test platform can't refuse to open a picker, so this doesn't use the window.
#[test]
fn only_advises_typing_a_path_where_that_is_possible() {
    let error = anyhow::anyhow!("no portal");
    assert_eq!(
        Picker::Folder.problem(&error),
        "We couldn't open the file picker: no portal. Check that your system's file picker works, then try again."
    );
    assert_eq!(
        Picker::TorrentFile.problem(&error),
        "We couldn't open the file picker: no portal. Type the path instead."
    );
    assert!(Picker::Folder.options().directories);
    assert!(Picker::TorrentFile.options().files);
}

#[gpui_kit::test]
async fn adds_a_torrent_with_chosen_files(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let file = save(
        root.path(),
        &Torrent::folder("season", &content(2), NO_TRACKER),
    );
    let mut ui = Ui::open(root.path(), cx).await;
    ui.wait_for_label("No torrents yet");
    ui.create_label(LabelKind::Category, "Series");
    ui.create_label(LabelKind::Tag, "new");

    ui.click("add-first");
    ui.click("choose-file");
    ui.cx.simulate_path_prompt_response(|_| Some(vec![file]));
    let expected = Draft::read(root.path().join("season.torrent").to_str().unwrap()).unwrap();
    let names: Vec<_> = expected
        .files()
        .unwrap()
        .iter()
        .map(|file| file.path.rsplit('/').next().unwrap().to_owned())
        .collect();
    ui.click_label(&format!("Download {}", names[0]));
    ui.pick(&format!("Priority of {}: Normal", names[1]), "High");
    ui.pick("Category: No category", "Series");
    ui.click_label("new");
    ui.click("confirm-add");
    ui.wait_for_no_dialog();

    ui.wait_for_label("Show details of season");
    let added = &ui.downloads.torrents()[0];
    let labels = ui.downloads.labels();
    assert_eq!(added.category, Some(labels.categories[0].id));
    assert_eq!(added.tags, [labels.tags[0].id]);
    let id = added.status.id;
    ui.click_label("Show details of season");
    let downloads = Arc::clone(&ui.downloads);
    ui.wait_for("the files", |_, _| {
        downloads
            .details(id)
            .is_some_and(|details| details.files.iter().map(|file| file.priority).eq([0, 7]))
    });
}

#[gpui_kit::test]
async fn explains_what_it_cannot_add(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;

    ui.click("add");
    ui.click("confirm-add");
    ui.wait_for_label("Paste a magnet link or choose a .torrent file.");

    // While the user types, nothing is wrong yet.
    ui.click("source");
    ui.type_text("film");
    ui.act(|window, _| assert!(window.try_find("add-problem").is_none()));
    ui.press("enter");
    ui.wait_for_label(
        "This isn't a magnet link or a .torrent file. Copy the whole link, or choose a file.",
    );

    ui.click("cancel-add");
    ui.wait_for_no_dialog();
    assert!(ui.downloads.torrents().is_empty());
}

#[gpui_kit::test]
async fn adds_a_magnet_link(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let link = film().magnet(NO_TRACKER);
    let mut ui = Ui::open(root.path(), cx).await;

    ui.click("add");
    ui.type_text(&link);
    ui.click("confirm-add");
    ui.wait_for_no_dialog();

    let downloads = Arc::clone(&ui.downloads);
    ui.wait_for("the torrent", |window, _| {
        downloads.torrents().first().is_some_and(|torrent| {
            let label = format!("Show details of {}", crate::format::name(&torrent.status));
            !window.find_all_by_label(&label).is_empty()
        })
    });
}

#[gpui_kit::test]
async fn pauses_and_resumes(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;
    ui.add(root.path(), &film());

    ui.click_label("Pause film.bin");
    ui.click_label("Resume film.bin");
    ui.wait_for_label("Pause film.bin");
}

#[gpui_kit::test]
async fn removes_a_torrent_and_its_files_only_if_asked(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let file = root.path().join("film.bin");
    fs::write(&file, content(1)).unwrap();
    let mut ui = Ui::open(root.path(), cx).await;

    ui.add(root.path(), &film());
    ui.click_label("Remove film.bin");
    ui.click_label("Cancel");
    ui.wait_for_no_dialog();
    assert_eq!(ui.downloads.torrents().len(), 1);

    ui.click_label("Remove film.bin");
    ui.click_label("Remove torrent");
    ui.wait_for_label("No torrents yet");
    assert!(file.exists());

    ui.wait_for_no_dialog();
    ui.add(root.path(), &film());
    ui.click_label("Remove film.bin");
    ui.click_label("Also delete the downloaded files");
    ui.click_label("Remove torrent");
    ui.wait_for("the file to go", |_, _| !file.exists());
}

#[gpui_kit::test]
async fn switches_themes_and_keeps_them(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;
    let mut seen = Vec::new();

    ui.click("settings");
    for theme in [Theme::Light, Theme::Dark, Theme::Grey] {
        ui.click_label(theme::name(theme));
        let main = ui.main.clone();
        ui.wait_for("the theme", |_, cx| main.read(cx).theme() == theme);
        seen.push(ui.act(|_, cx| ActiveTheme::global(cx).background));
    }
    assert!(seen[0] != seen[1] && seen[1] != seen[2] && seen[0] != seen[2]);

    ui.press("escape");
    ui.wait_for_no_dialog();
    ui.act(|window, cx| {
        // So that only the saved theme can bring grey back.
        theme::apply(Theme::Light, WindowAppearance::Light, window, cx);
        window.remove_window();
    });
    let Ui {
        cx,
        main,
        downloads,
        ..
    } = ui;
    drop(main);
    // GPUI releases what was dropped at the end of the next update.
    cx.update(|_| {});
    // The database stays locked while anything still uses it.
    drop(Arc::into_inner(downloads).expect("the closed window lets go of the torrents"));

    let mut ui = Ui::open(root.path(), cx).await;
    let background = ui.act(|_, cx| ActiveTheme::global(cx).background);
    assert_eq!(background, seen[2]);
}

#[gpui_kit::test]
async fn follows_the_system_theme_live(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;

    for (appearance, dark) in [
        (WindowAppearance::Dark, true),
        (WindowAppearance::Light, false),
        (WindowAppearance::Dark, true),
    ] {
        ui.change_system_theme(appearance);
        assert_eq!(ui.is_dark(), dark);
    }

    // A chosen theme stays, whatever the system does.
    ui.click("settings");
    ui.click_label("Light");
    ui.wait_for("the light theme", |_, cx| {
        !ActiveTheme::global(cx).is_dark()
    });
    ui.change_system_theme(WindowAppearance::Light);
    ui.change_system_theme(WindowAppearance::Dark);
    assert!(!ui.is_dark());
}

#[gpui_kit::test]
async fn sorts_torrents_with_categories(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;
    ui.add(root.path(), &film());
    ui.add(root.path(), &song());
    ui.create_label(LabelKind::Category, "Films");

    // A name that is taken is refused, and can be corrected.
    ui.click("new-category");
    ui.type_text("films");
    ui.click("save-label");
    ui.wait_for_label("You already have a category called films. Choose another name.");
    ui.click("cancel-label");
    ui.wait_for_no_dialog();

    ui.click_label("Show details of film.bin");
    ui.open_tab("Settings");
    ui.pick("Category: No category", "Films");
    ui.click_label("Films, 1 torrent");
    ui.wait_for("the filter", |window, _| {
        window.try_find_by_label("Pause film.bin").is_some()
            && window.try_find_by_label("Pause song.bin").is_none()
    });

    ui.pick("Change Films", "Rename");
    ui.press("secondary-a");
    ui.type_text("Movies");
    ui.press("enter");
    ui.wait_for_no_dialog();
    ui.wait_for_label("Movies, 1 torrent");

    ui.pick("Change Movies", "Delete");
    ui.click_label("Delete category");
    // The filter is gone, so both torrents are back.
    ui.wait_for_label("Pause song.bin");
    ui.wait_for_label("Pause film.bin");
    assert_eq!(ui.downloads.torrents().len(), 2);
    assert_eq!(ui.downloads.labels().categories.len(), 0);
}

#[gpui_kit::test]
async fn gives_a_torrent_many_tags(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;
    ui.add(root.path(), &film());
    ui.create_label(LabelKind::Tag, "old");
    ui.create_label(LabelKind::Tag, "short");

    ui.click_label("Show details of film.bin");
    ui.open_tab("Settings");
    ui.click_label("old");
    ui.click_label("short");
    ui.wait_for_label("old, 1 torrent");
    ui.wait_for_label("short, 1 torrent");

    ui.click_label("old");
    ui.click_label("old, 0 torrents");
    ui.wait_for_label("No torrents here");
}

#[gpui_kit::test]
async fn fetches_details_only_for_expanded_torrents(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;
    let film = ui.add(root.path(), &film());
    let song = ui.add(root.path(), &song());
    let downloads = Arc::clone(&ui.downloads);

    ui.click_label("Show details of film.bin");
    ui.wait_for("the details", |_, _| downloads.details(film).is_some());
    assert!(downloads.details(song).is_none());

    ui.click_label("Hide details of film.bin");
    ui.wait_for("the details to go", |_, _| {
        downloads.details(film).is_none()
    });
}

#[gpui_kit::test]
async fn shows_the_same_peers_as_the_engine(cx: &mut TestAppContext) {
    let (root, other) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let tracker = Tracker::start();
    let data = content(4);
    let torrent = Torrent::new("film.bin", &data, &tracker.url(), false);
    // Two complete clients would hang up on each other, so this one misses the second half.
    let mut half = data;
    half[2 * PIECE_SIZE..].fill(0);
    fs::write(other.path().join("film.bin"), half).unwrap();
    let peer = Downloads::start(&other.path().join("torrents.db"), &config(), |_| {}).unwrap();
    add(&peer, other.path(), &torrent);
    crate::core::tests::support::wait_for("the peer", || tracker.peers() > 0);

    let mut ui = Ui::open(root.path(), cx).await;
    let id = ui.add(root.path(), &torrent);
    ui.click_label("Show details of film.bin");
    ui.open_tab("Peers");
    let (main, downloads) = (ui.main.clone(), Arc::clone(&ui.downloads));
    let same_peers = |count: usize, cx: &App| {
        let shown = main.read(cx).panel(id).unwrap().read(cx).peer_addresses(cx);
        let Some(details) = downloads.details(id) else {
            return false;
        };
        let mut connected: Vec<_> = details
            .peers
            .iter()
            .map(|peer| peer.address.clone())
            .collect();
        connected.sort();
        shown.len() == count && shown == connected
    };
    ui.wait_for("the peer to join", |_, cx| same_peers(1, cx));

    drop(peer);
    ui.wait_for("the peer to leave", |_, cx| same_peers(0, cx));
}

#[gpui_kit::test]
async fn opens_every_tab(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;
    let id = ui.add(
        root.path(),
        &Torrent::folder("season", &content(2), NO_TRACKER),
    );
    ui.click_label("Show details of season");
    let downloads = Arc::clone(&ui.downloads);
    ui.wait_for("the details", |_, _| downloads.details(id).is_some());

    for (tab, shown) in [
        ("Info", "Save folder"),
        ("Content", "Download season"),
        ("Settings", "Category: No category"),
        ("Trackers", "Tracker list"),
        ("Peers", "Connected peers"),
        ("Speed", "Download 0.0 kB/s"),
        ("Log", "Events"),
    ] {
        ui.open_tab(tab);
        ui.wait_for_label(shown);
    }

    // Skipping the folder in the Content tab reaches the engine.
    ui.open_tab("Content");
    ui.click_label("Download season");
    ui.wait_for("the skipped files", |_, _| {
        downloads
            .details(id)
            .is_some_and(|details| details.files.iter().all(|file| file.priority == 0))
    });
}

#[gpui_kit::test]
async fn shows_problems_and_crashes(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let mut ui = Ui::open(root.path(), cx).await;

    ui.act(|window, cx| {
        // The same problem again doesn't pile up.
        show_problem("The disk is full".into(), window, cx);
        show_problem("The disk is full".into(), window, cx);
        let reporter = Arc::new(Reporter::open(root.path(), "test versions".into()));
        report::show_bad_ending(BadEnding::Crashed, reporter, window, cx);
        assert_eq!(window.notifications(cx).len(), 2);
    });
    ui.click_label("View report");
    ui.wait_for_label("Copy report");
}

#[gpui_kit::test]
async fn shares_a_report_from_the_settings(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    fs::create_dir(root.path().join("logs")).unwrap();
    let log = (0..10_000).fold(String::new(), |log, line| log + &format!("line {line}\n"));
    fs::write(root.path().join("logs/rbittorrent.log"), log).unwrap();
    let mut ui = Ui::open(root.path(), cx).await;

    ui.click_label("Settings");
    ui.click_label("View report");
    ui.click_label("Copy report");
    let copied = ui.cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.starts_with("test versions\n"), "{copied}");
    assert!(copied.contains("line 9999\n"));
    assert!(!copied.contains("line 0\n"));

    let file = root.path().join("saved.md");
    ui.click_label("Save report");
    ui.cx.simulate_new_path_selection(|_| Some(file.clone()));
    ui.wait_for("the file", |_, _| {
        fs::read_to_string(&file).is_ok_and(|text| text.contains("line 9999\n"))
    });
    assert!(fs::read_to_string(&file).unwrap().contains("line 0\n"));
}

#[gpui_kit::test]
fn explains_why_torrents_cannot_be_opened(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::load(cx);
        let startup = Startup {
            reporter: Reporter::open(root.path(), "test versions".into()),
            downloads: Err(anyhow::anyhow!("rBittorrent is already open.")),
            inbox: inbox().0,
            bad_ending: None,
        };
        open_main_window(startup, cx);
    });
    cx.run_until_parked();

    let window = cx.windows()[0];
    let label = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find_all_by_label("View report").len(), 1);
            window.find("startup-problem").label().map(str::to_owned)
        })
        .unwrap();
    assert_eq!(label.as_deref(), Some("rBittorrent is already open."));
}

/// Opens everything that closing must finish, as if the app had just started.
fn start(root: &Path) -> (Downloads, Inbox, Reporter) {
    let (inbox, on_news) = inbox();
    let downloads = Downloads::start(&root.join("torrents.db"), &config(), on_news).unwrap();
    let reporter = Reporter::open(root, "test versions".into());
    reporter.begin().unwrap();
    (downloads, inbox, reporter)
}

#[gpui_kit::test]
fn quitting_closes_everything(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = TempDir::new().unwrap();
    let (downloads, inbox, reporter) = start(root.path());
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::load(cx);
        let startup = Startup {
            downloads: Ok(downloads),
            inbox,
            reporter,
            bad_ending: None,
        };
        open_main_window(startup, cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(root.path().join("running").exists());

    cx.quit();

    assert!(!root.path().join("running").exists());
}

#[test]
fn closing_finishes_jobs_before_the_engine_stops() {
    let root = TempDir::new().unwrap();
    let (downloads, _inbox, reporter) = start(root.path());
    let torrent = Torrent::new("late.bin", &content(1), NO_TRACKER, false);
    let id = add(&downloads, root.path(), &torrent);
    let downloads = Arc::new(downloads);
    let jobs = Jobs::default();
    let (done, _) = jobs.queue();
    let for_job = Arc::clone(&downloads);
    let job = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        let result = for_job.pause(id);
        drop(done);
        result
    });

    close(&jobs, &downloads, &reporter);

    job.join().unwrap().unwrap();
    downloads.resume(id).unwrap_err();
    assert!(!root.path().join("running").exists());
}

#[test]
fn closes_and_reports_failure_if_the_window_cannot_open() {
    let root = TempDir::new().unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "app::tests::app_without_a_window"])
        .args(["--ignored", "--nocapture"])
        .env(NO_WINDOW_FOLDER, root.path())
        .output()
        .unwrap();

    let errors = String::from_utf8_lossy(&output.stderr);
    // A failed test would end with 101.
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(
        errors.contains("We couldn't open the main window: no graphics."),
        "{errors}"
    );
    assert!(root.path().join("torrents.db").exists());
    assert!(!root.path().join("running").exists());
}

/// Runs in its own process, because it ends the process.
#[gpui_kit::test]
#[ignore = "started by closes_and_reports_failure_if_the_window_cannot_open"]
fn app_without_a_window(cx: &mut TestAppContext) {
    let Some(root) = env::var_os(NO_WINDOW_FOLDER).map(PathBuf::from) else {
        return;
    };
    cx.executor().allow_parking();
    let (downloads, _inbox, reporter) = start(&root);
    let window = gpui_kit::Task::ready(Err::<(), _>(anyhow::anyhow!("no graphics")));
    let on_failure = move || close(&Jobs::default(), &downloads, &reporter);
    cx.update(|cx| exit_if_it_fails(window, on_failure, cx));
    cx.run_until_parked();
}
