//! The dialog that adds a torrent.

use super::{
    Picker,
    files::FileTree,
    folder_field,
    labels::{self, close, problem},
    library::Library,
    pick_folder, pick_path,
};
use crate::{
    core::{AddOptions, Draft, is_magnet_link},
    format,
};
use anyhow::{Result, ensure};
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, SharedString, Subscription, Task,
    Window,
    component::{
        ActiveTheme, Disableable, WindowExt,
        button::{Button, ButtonVariants},
        dialog::DialogId,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

/// Opens the dialog.
pub fn open(library: &Entity<Library>, window: &mut Window, cx: &mut App) {
    let library = library.clone();
    let form = cx.new(|cx| AddForm::new(library, window, cx));
    let content = form.clone();
    let dialog = window.open_dialog(cx, move |dialog, _, _| {
        let confirmed = content.clone();
        dialog
            .title("Add torrent")
            .w(px(680.))
            // A stray click would lose what the user chose.
            .overlay_closable(false)
            .child(content.clone())
            // For the Enter key. The form closes the dialog itself, once the torrent is added.
            .on_ok(move |_, window, cx| {
                confirmed.update(cx, |form, cx| form.add(window, cx));
                false
            })
    });
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.source
            .update(cx, |source, cx| source.focus(window, cx));
    });
}

struct AddForm {
    library: Entity<Library>,
    /// A magnet link or the path of a `.torrent` file.
    source: Entity<InputState>,
    /// The torrent that `source` names, if it is valid.
    draft: Option<Arc<Draft>>,
    /// Empty for magnet links, which don't include the file list.
    files: Option<Entity<FileTree>>,
    /// Dropping this stops waiting for a source that the user has changed since.
    reading: Task<()>,
    folder: PathBuf,
    category: Option<i64>,
    tags: Vec<i64>,
    adding: bool,
    error: Option<SharedString>,
    dialog: Option<DialogId>,
    subscriptions: Vec<Subscription>,
}

impl AddForm {
    fn new(library: Entity<Library>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source =
            cx.new(|cx| InputState::new(window, cx).placeholder("Magnet link or .torrent file"));
        let changes = cx.subscribe_in(&source, window, |form, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                form.read_source(window, cx);
            }
        });
        let new_labels = cx.observe(&library, |_, _, cx| cx.notify());
        let folder = library.read(cx).settings.folder.clone();
        Self {
            library,
            source,
            draft: None,
            files: None,
            reading: Task::ready(()),
            folder,
            category: None,
            tags: Vec::new(),
            adding: false,
            error: None,
            dialog: None,
            subscriptions: vec![changes, new_labels],
        }
    }

    /// Shows what the source holds. Stays quiet if it isn't valid, since the user may still type.
    fn read_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        self.files = None;
        self.error = None;
        cx.notify();
        let source = self.source.read(cx).value().trim().to_owned();
        if source.is_empty() {
            self.reading = Task::ready(());
            return;
        }
        let draft = cx.background_spawn(async move { Draft::read(&source) });
        self.reading = cx.spawn_in(window, async move |form, cx| {
            let Ok(draft) = draft.await else {
                return;
            };
            // Fails only if the dialog closed meanwhile.
            let _ = form.update_in(cx, |form, window, cx| form.show(draft, window, cx));
        });
    }

    fn show(&mut self, draft: Draft, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(files) = draft.files() {
            let files = cx.new(|_| FileTree::new(files, false));
            // The size of the selected files is shown outside of the tree.
            self.subscriptions
                .push(cx.observe(&files, |_, _, cx| cx.notify()));
            self.files = Some(files);
        }
        self.draft = Some(Arc::new(draft));
        cx.notify();
    }

    fn choose_file(window: &mut Window, cx: &mut Context<Self>) {
        pick_path(
            Picker::TorrentFile,
            window,
            cx,
            |form: &mut Self, path, window, cx| {
                let path = path.to_string_lossy().into_owned();
                form.source
                    .update(cx, |source, cx| source.set_value(path, window, cx));
                // Setting a value doesn't count as a change by the user.
                form.read_source(window, cx);
            },
        );
    }

    fn choose_folder(window: &mut Window, cx: &mut Context<Self>) {
        pick_folder(window, cx, |form: &mut Self, folder, _, cx| {
            form.folder = folder;
            cx.notify();
        });
    }

    /// Adds the torrent and closes the dialog, or shows why that isn't possible.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        self.adding = true;
        self.error = None;
        cx.notify();
        let source = self.source.read(cx).value().trim().to_owned();
        let draft = self.draft.clone();
        let priorities = self
            .files
            .as_ref()
            .map_or_else(BTreeMap::new, |files| files.read(cx).priorities());
        let folder = self.folder.clone();
        let (category, tags) = (self.category, self.tags.clone());
        let job = self.library.update(cx, |library, cx| {
            library.run(cx, move |downloads| {
                let draft = match draft {
                    Some(draft) => draft,
                    None => read(&source)?,
                };
                downloads.add(
                    &draft,
                    &AddOptions {
                        folder: &folder,
                        priorities: &priorities,
                        category,
                        tags: &tags,
                    },
                )
            })
        });
        cx.spawn_in(window, async move |form, cx| {
            let result = job.await;
            // Fails only if the dialog closed meanwhile.
            let _ = form.update_in(cx, |form, window, cx| {
                form.adding = false;
                match result {
                    Ok(_) => close(form.dialog, window, cx),
                    Err(error) => form.error = Some(format!("{error:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Controls to pick a category and tags.
    fn labels(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let labels = &self.library.read(cx).labels;
        let (for_category, for_tags) = (cx.entity(), cx.entity());
        let category = labels::category_picker(
            &self.library,
            labels,
            self.category,
            move |category, _, cx| {
                for_category.update(cx, |form, cx| {
                    form.category = category;
                    cx.notify();
                });
            },
        );
        let tags = labels::tag_picker(
            &self.library,
            labels,
            &self.tags,
            move |tag, chosen, _, cx| {
                for_tags.update(cx, |form, cx| {
                    form.tags.retain(|&other| other != tag);
                    if chosen {
                        form.tags.push(tag);
                    }
                    cx.notify();
                });
            },
        );
        v_flex()
            .gap_4()
            .child(section("Category", category, cx))
            .child(section("Tags", tags, cx))
    }

    fn buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dialog = self.dialog;
        h_flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("cancel-add")
                    .label("Cancel")
                    .on_click(move |_, window, cx| close(dialog, window, cx)),
            )
            .child(
                Button::new("confirm-add")
                    .primary()
                    .label("Add torrent")
                    .disabled(self.adding)
                    .on_click(cx.listener(|form, _, window, cx| form.add(window, cx))),
            )
    }

    /// Describes what will be downloaded.
    fn preview(&self, cx: &App) -> Option<SharedString> {
        let draft = self.draft.as_ref()?;
        let name = match draft.name.as_str() {
            "" => "Unnamed torrent",
            name => name,
        };
        let text = match &self.files {
            Some(files) => format!("{name}, {} selected", format::size(files.read(cx).wanted())),
            None => format!("{name}. You can choose files after a peer sends the list."),
        };
        Some(text.into())
    }
}

/// Reads a source that the user wants to add, although it has no valid draft yet.
fn read(source: &str) -> Result<Arc<Draft>> {
    ensure!(
        !source.is_empty(),
        "Paste a magnet link or choose a .torrent file."
    );
    let looks_like_a_file = source.contains(['/', '\\', '.']);
    ensure!(
        is_magnet_link(source) || looks_like_a_file,
        "This isn't a magnet link or a .torrent file. Copy the whole link, or choose a file."
    );
    Ok(Arc::new(Draft::read(source)?))
}

/// A control with its name above it.
fn section(name: &'static str, control: AnyElement, cx: &App) -> impl IntoElement + use<> {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(control)
}

impl Render for AddForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = folder_field(
            "choose-folder",
            &self.folder,
            cx.listener(|_, _, window, cx| Self::choose_folder(window, cx)),
        );
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().child(
                            Input::new(&self.source)
                                .id("source")
                                .aria_label("Magnet link or .torrent file"),
                        ),
                    )
                    .child(
                        Button::new("choose-file").label("Choose file").on_click(
                            cx.listener(|_, _, window, cx| Self::choose_file(window, cx)),
                        ),
                    ),
            )
            .children(self.preview(cx).map(|text| div().text_sm().child(text)))
            .children(self.files.clone().map(|files| {
                div()
                    .h(px(220.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .p_1()
                    .child(files)
            }))
            .child(section("Save in", folder, cx))
            .child(self.labels(cx))
            .children(
                self.error
                    .clone()
                    .map(|error| problem("add-problem", error, cx)),
            )
            .child(self.buttons(cx))
    }
}
