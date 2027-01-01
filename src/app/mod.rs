//! The GPUI interface.

mod add;
mod files;
mod icons;
mod labels;
mod library;
mod main_window;
mod panel;
mod peers;
mod report;
mod settings;
mod sidebar;
#[cfg(test)]
mod tests;
mod theme;

pub use library::{Inbox, inbox};

use crate::core::{BadEnding, Downloads, Reporter};
use anyhow::Result;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, ElementId, IntoElement, PathPromptOptions,
    Render, Role, SharedString, TestSupportExt, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
    component::{ActiveTheme, Sizable, button::Button, h_flex, v_flex},
    div,
    prelude::*,
    px, size,
};
use library::{Jobs, Library, show_problem};
use main_window::MainWindow;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// What the interface needs from the rest of the app.
pub struct Startup {
    /// The user's torrents, or why they couldn't be opened.
    pub downloads: Result<Downloads>,
    /// Gets the news from `downloads`.
    pub inbox: Inbox,
    pub reporter: Reporter,
    /// How the app ended last time, if the user should know.
    pub bad_ending: Option<BadEnding>,
}

/// Runs the interface until the main window closes, then saves all progress.
pub fn run(startup: Startup) {
    gpui_kit::application()
        .with_assets(icons::Icons)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::load(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            open_main_window(startup, cx);
        });
}

fn open_main_window(startup: Startup, cx: &mut App) {
    let Startup {
        downloads,
        inbox,
        reporter,
        bad_ending,
    } = startup;
    let reporter = Arc::new(reporter);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("rBittorrent".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1100.), px(720.)),
            cx,
        ))),
        // Below this, the details of a torrent no longer fit.
        window_min_size: Some(size(px(760.), px(480.))),
        // Linux desktops use this to find the icon in rbittorrent.desktop.
        app_id: Some("rbittorrent".into()),
        ..Default::default()
    };
    match downloads {
        Ok(downloads) => {
            let downloads = Arc::new(downloads);
            let jobs = Jobs::default();
            let close = {
                let (downloads, jobs) = (Arc::clone(&downloads), jobs.clone());
                let reporter = Arc::clone(&reporter);
                move || close(&jobs, &downloads, &reporter)
            };
            let on_quit = close.clone();
            cx.on_app_quit(move |_| {
                // Here and not in a future, which GPUI only gives a moment to finish. On macOS,
                // nothing after this is sure to run.
                on_quit();
                std::future::ready(())
            })
            .detach();
            let window = gpui_kit::open_window(options, cx, move |window, cx| {
                let library = Library::open(downloads, inbox, jobs, window, cx);
                if let Some(ending) = bad_ending {
                    let reporter = Arc::clone(&reporter);
                    window.defer(cx, move |window, cx| {
                        report::show_bad_ending(ending, reporter, window, cx);
                    });
                }
                cx.new(|cx| MainWindow::new(library, reporter, window, cx))
            });
            exit_if_it_fails(window, close, cx);
        }
        Err(error) => {
            tracing::error!("We couldn't open the torrents: {error:#}");
            let problem = StartupProblem {
                message: format!("{error:#}").into(),
                reporter: Arc::clone(&reporter),
            };
            let window = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| problem));
            // Not `end`: another copy of the app may be running.
            exit_if_it_fails(window, move || reporter.flush(), cx);
        }
    }
}

/// Finishes what the user started, saves all progress, and notes that the app closed properly.
fn close(jobs: &Jobs, downloads: &Downloads, reporter: &Reporter) {
    jobs.finish();
    downloads.close();
    reporter.end();
}

/// Ends the app if its window can't open. Calls `close` first, because exiting skips what normally
/// runs when the app quits.
fn exit_if_it_fails<T: 'static>(
    window: gpui_kit::Task<Result<T>>,
    close: impl FnOnce() + 'static,
    cx: &App,
) {
    cx.spawn(async move |_| {
        if let Err(error) = window.await {
            tracing::error!("We couldn't open the main window: {error:#}");
            eprintln!(
                "We couldn't open the main window: {error:#}. Update your graphics driver, then open rBittorrent again."
            );
            close();
            // Quitting normally would report success to whatever started the app.
            std::process::exit(1);
        }
    })
    .detach();
}

/// Replaces the main window if the user's torrents can't be opened.
struct StartupProblem {
    message: SharedString,
    reporter: Arc<Reporter>,
}

impl Render for StartupProblem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_8()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(v_flex().text_xl().child("We couldn't open your torrents"))
            .child(
                v_flex()
                    .id("startup-problem")
                    .role(Role::Alert)
                    .aria_label(self.message.clone())
                    .test_support()
                    .child(self.message.clone()),
            )
            .child(report::button(&self.reporter))
    }
}

/// Names an element after the item it belongs to.
fn element(name: &'static str, id: i64) -> ElementId {
    // Database ids are never negative.
    (name, id.unsigned_abs()).into()
}

/// Shows a folder, with a button to choose another one.
fn folder_field(
    id: &'static str,
    folder: &Path,
    choose: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .child(folder.display().to_string()),
        )
        .child(
            Button::new(id)
                .small()
                .label("Choose folder")
                .on_click(choose),
        )
        .into_any_element()
}

/// Lets the user pick a folder.
fn pick_folder<T: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
    picked: impl FnOnce(&mut T, PathBuf, &mut Window, &mut Context<T>) + 'static,
) {
    pick_path(Picker::Folder, window, cx, picked);
}

/// What the user can pick with the system's file picker.
#[derive(Clone, Copy)]
enum Picker {
    Folder,
    TorrentFile,
}

impl Picker {
    fn options(self) -> PathPromptOptions {
        let (directories, prompt) = match self {
            Self::Folder => (true, "Choose a folder"),
            Self::TorrentFile => (false, "Choose a .torrent file"),
        };
        PathPromptOptions {
            files: !directories,
            directories,
            multiple: false,
            prompt: Some(prompt.into()),
        }
    }

    /// Explains that the picker couldn't open, and what the user can do instead.
    fn problem(self, error: &anyhow::Error) -> String {
        let advice = match self {
            // Folders have no text field to type in.
            Self::Folder => "Check that your system's file picker works, then try again.",
            Self::TorrentFile => "Type the path instead.",
        };
        picker_problem(error, advice)
    }
}

/// Explains that the system's file picker couldn't open, and what the user can do instead.
fn picker_problem(error: &anyhow::Error, advice: &str) -> String {
    format!("We couldn't open the file picker: {error:#}. {advice}")
}

/// Lets the user pick a file or folder. Nothing happens if they cancel.
fn pick_path<T: 'static>(
    kind: Picker,
    window: &mut Window,
    cx: &mut Context<T>,
    picked: impl FnOnce(&mut T, PathBuf, &mut Window, &mut Context<T>) + 'static,
) {
    let paths = cx.prompt_for_paths(kind.options());
    cx.spawn_in(window, async move |view, cx| {
        // Fails only if the app is closing.
        let Ok(paths) = paths.await else {
            return;
        };
        // Fails only if the window or the view closed meanwhile.
        let _ = view.update_in(cx, |view, window, cx| match paths {
            Ok(paths) => {
                if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                    picked(view, path, window, cx);
                }
            }
            Err(error) => {
                tracing::error!("We couldn't open the file picker: {error:#}");
                show_problem(kind.problem(&error), window, cx);
            }
        });
    })
    .detach();
}
