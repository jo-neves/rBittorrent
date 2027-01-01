//! The main window: the list of torrents, each of which expands to show its details.

use super::{
    add, element,
    library::{Library, run},
    panel::Panel,
    settings,
    sidebar::{Filter, Sidebar},
    theme,
};
use crate::{
    core::{LabelKind, Labels, Theme, Torrent},
    format,
};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, IntoElement, ListAlignment, ListState, Render, Role,
    SharedString, Stateful, Subscription, TestSupportExt, Window, WindowAppearance, assets,
    component::{
        ActiveTheme, Icon, IconName, Sizable, WindowExt,
        button::{Button, ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        dialog::DialogButtonProps,
        h_flex,
        progress::Progress,
        scroll::ScrollableElement,
        v_flex,
    },
    div, list,
    prelude::*,
    px, relative,
};
use std::{collections::BTreeMap, ops::Range, rc::Rc};

pub struct MainWindow {
    library: Entity<Library>,
    filter: Filter,
    versions: SharedString,
    /// The torrents that pass the filter, oldest first.
    shown: Vec<i64>,
    list: ListState,
    /// The expanded torrents.
    panels: BTreeMap<i64, Entity<Panel>>,
    /// The torrents whose details the engine was last asked for.
    watched: Vec<i64>,
    /// The theme that was applied last.
    theme: Theme,
    _subscriptions: [Subscription; 2],
}

impl MainWindow {
    /// `versions` is shown to help with bug reports.
    pub fn new(
        library: Entity<Library>,
        versions: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let updates = cx.observe_in(&library, window, |main, _, window, cx| {
            main.update(window, cx);
        });
        let appearance = cx.observe_window_appearance(window, |main, window, cx| {
            main.follow_system(window.appearance(), window, cx);
        });
        let theme = library.read(cx).settings.theme;
        theme::apply(theme, window.appearance(), window, cx);
        let shown: Vec<_> = library
            .read(cx)
            .torrents
            .iter()
            .map(|torrent| torrent.status.id)
            .collect();
        Self {
            library,
            filter: Filter::All,
            versions,
            list: ListState::new(shown.len(), ListAlignment::Top, px(400.)),
            shown,
            panels: BTreeMap::new(),
            watched: Vec::new(),
            theme,
            _subscriptions: [updates, appearance],
        }
    }

    #[cfg(test)]
    pub(super) fn theme(&self) -> Theme {
        self.theme
    }

    #[cfg(test)]
    pub(super) fn panel(&self, id: i64) -> Option<&Entity<Panel>> {
        self.panels.get(&id)
    }

    /// Follows a change of the system's theme, unless the user chose another one.
    pub(super) fn follow_system(
        &mut self,
        system: WindowAppearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.theme == Theme::System {
            theme::apply(self.theme, system, window, cx);
        }
    }

    /// Follows a change in the library.
    fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Library {
            torrents,
            labels,
            settings,
            ..
        } = self.library.read(cx);
        if let Filter::Label(kind, id) = self.filter
            && labels.name(kind, id).is_none()
        {
            self.filter = Filter::All;
        }
        self.panels
            .retain(|&id, _| torrents.iter().any(|torrent| torrent.status.id == id));
        let theme = settings.theme;
        if theme != self.theme {
            self.theme = theme;
            theme::apply(theme, window.appearance(), window, cx);
        }
        self.show(cx);
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.show(cx);
    }

    /// Updates the list to the torrents that pass the filter.
    fn show(&mut self, cx: &mut Context<Self>) {
        let shown: Vec<_> = self
            .library
            .read(cx)
            .torrents
            .iter()
            .filter(|torrent| self.filter.matches(torrent))
            .map(|torrent| torrent.status.id)
            .collect();
        // Replacing only what differs keeps the scroll position.
        if let Some((old, new)) = difference(&self.shown, &shown) {
            self.list.splice(old, new);
            self.shown = shown;
        }
        self.watch(cx);
        cx.notify();
    }

    /// Asks the engine for the details of the torrents that are expanded, and no others.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let watched: Vec<_> = self
            .shown
            .iter()
            .copied()
            .filter(|id| self.panels.contains_key(id))
            .collect();
        if watched == self.watched {
            return;
        }
        self.watched.clone_from(&watched);
        self.library.update(cx, |library, cx| {
            // Fails only if the engine stopped, which the user was already told.
            library
                .run(cx, move |downloads| downloads.watch(watched))
                .detach();
        });
    }

    /// Expands or collapses a torrent.
    fn toggle(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.panels.remove(&id).is_none() {
            let library = self.library.clone();
            let panel = cx.new(|cx| Panel::new(library, id, window, cx));
            self.panels.insert(id, panel);
        }
        if let Some(row) = self.shown.iter().position(|&shown| shown == id) {
            self.list.remeasure_items(row..row + 1);
        }
        self.watch(cx);
        cx.notify();
    }

    fn row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let library = self.library.read(cx);
        // Missing for a moment if the list is drawn before it is updated.
        let Some(torrent) = self.shown.get(row).and_then(|&id| library.torrent(id)) else {
            return div().into_any_element();
        };
        let status = &torrent.status;
        let id = status.id;
        let name = format::name(status).to_owned();
        let panel = self.panels.get(&id).cloned();
        let is_open = panel.is_some();
        let can_resume = status.paused || !status.error.is_empty();
        let description = description(torrent, &library.labels, cx)
            .on_click(cx.listener(move |main, _, window, cx| main.toggle(id, window, cx)));

        let arrow = if is_open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let toggle = Button::new("details")
            .small()
            .ghost()
            .icon(arrow)
            .accessibility_label(format!(
                "{} details of {name}",
                if is_open { "Hide" } else { "Show" }
            ))
            .on_click(cx.listener(move |main, _, window, cx| main.toggle(id, window, cx)));
        v_flex()
            .id(element("torrent", id))
            .w_full()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .child(toggle)
                    .child(description)
                    .child(pause_button(&self.library, id, &name, can_resume))
                    .child(remove_button(&self.library, id, name)),
            )
            .children(panel)
            .into_any_element()
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(add_button("add", &self.library))
            .child(div().flex_1())
            .child(
                Button::new("settings")
                    .ghost()
                    .icon(IconName::Settings)
                    .tooltip("Settings")
                    .accessibility_label("Settings")
                    .on_click(cx.listener(|main, _, window, cx| {
                        settings::open(&main.library, window, cx);
                    })),
            )
    }

    /// Explains why there is nothing in the list.
    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_torrents = !self.library.read(cx).torrents.is_empty();
        let text = if has_torrents {
            "No torrents here"
        } else {
            "No torrents yet"
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .id("empty-list")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text)
                    .text_xl()
                    .child(text),
            )
            .when(!has_torrents, |empty| {
                empty.child(add_button("add-first", &self.library)).child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(self.versions.clone()),
                )
            })
            .into_any_element()
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let torrents = if self.shown.is_empty() {
            self.empty(cx)
        } else {
            list(
                self.list.clone(),
                cx.processor(|main, row, _, cx| main.row(row, cx)),
            )
            .size_full()
            .into_any_element()
        };
        let main = cx.entity();
        let sidebar = Sidebar {
            library: self.library.clone(),
            current: self.filter,
            pick: Rc::new(move |filter, cx| {
                main.update(cx, |main, cx| main.set_filter(filter, cx));
            }),
        };
        h_flex()
            .size_full()
            .items_start()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(sidebar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.toolbar(cx))
                    .child(
                        div()
                            .id("torrents")
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(torrents)
                            .vertical_scrollbar(&self.list),
                    ),
            )
    }
}

fn add_button(id: &'static str, library: &Entity<Library>) -> Button {
    let library = library.clone();
    Button::new(id)
        .primary()
        .icon(IconName::Plus)
        .label("Add torrent")
        .on_click(move |_, window, cx| add::open(&library, window, cx))
}

/// A torrent's name, labels, progress and state.
fn description(torrent: &Torrent, labels: &Labels, cx: &App) -> Stateful<Div> {
    let status = &torrent.status;
    let name = format::name(status).to_owned();
    let percent = format::percent(status.done, status.wanted);
    let labels = label_names(torrent, labels);
    let summary = format::summary(torrent);
    let muted = cx.theme().muted_foreground;
    let summary_color = if status.error.is_empty() {
        muted
    } else {
        cx.theme().danger
    };
    v_flex()
        .id("description")
        .flex_1()
        .min_w_0()
        .gap_1()
        .cursor_pointer()
        .child(
            h_flex()
                .gap_2()
                .child(div().min_w_0().truncate().child(name.clone()))
                .children(labels.map(|labels| {
                    div()
                        .flex_none()
                        // Leaves room for the torrent's name.
                        .max_w(relative(0.4))
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(labels)
                })),
        )
        .child(
            Progress::new("progress")
                .accessibility_label(format!("Progress of {name}"))
                .value(f32::from(percent)),
        )
        .child(
            div()
                .id("summary")
                .role(Role::Label)
                .aria_label(summary.clone())
                .test_support()
                .truncate()
                .text_sm()
                .text_color(summary_color)
                .child(summary),
        )
}

fn pause_button(library: &Entity<Library>, id: i64, name: &str, can_resume: bool) -> Button {
    let library = library.clone();
    let (icon, action) = if can_resume {
        (IconName::Play, "Resume")
    } else {
        (IconName::Pause, "Pause")
    };
    Button::new("pause")
        .small()
        .ghost()
        .icon(icon)
        .tooltip(action)
        .accessibility_label(format!("{action} {name}"))
        .on_click(move |_, window, cx| {
            run(&library, window, cx, move |downloads| {
                if can_resume {
                    downloads.resume(id)
                } else {
                    downloads.pause(id)
                }
            });
        })
}

fn remove_button(library: &Entity<Library>, id: i64, name: String) -> Button {
    let library = library.clone();
    Button::new("remove")
        .small()
        .ghost()
        .icon(Icon::new(assets::IconName::Trash))
        .tooltip("Remove")
        .accessibility_label(format!("Remove {name}"))
        .on_click(move |_, window, cx| ask_to_remove(&library, id, &name, window, cx))
}

/// Asks before removing a torrent, and whether its files should go too.
fn ask_to_remove(
    library: &Entity<Library>,
    id: i64,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let library = library.clone();
    let title: SharedString = format!("Remove {name}?").into();
    let delete_files = cx.new(|_| false);
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let library = library.clone();
        let (choice, chosen) = (delete_files.clone(), delete_files.clone());
        dialog
            .title(title.clone())
            .description(
                "It leaves your list. The downloaded files stay, unless you delete them too.",
            )
            .child(
                Checkbox::new("delete-files")
                    .label("Also delete the downloaded files")
                    .checked(*delete_files.read(cx))
                    .on_change(move |&checked, window, cx| {
                        choice.write(cx, checked);
                        window.refresh();
                    }),
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Remove torrent")
                    .ok_variant(ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        let delete_files = *chosen.read(cx);
                        run(&library, window, cx, move |downloads| {
                            downloads.remove(id, delete_files)
                        });
                        true
                    }),
            )
    });
}

/// Lists a torrent's category and tags, if it has any.
fn label_names(torrent: &Torrent, labels: &Labels) -> Option<String> {
    let category = torrent
        .category
        .and_then(|id| labels.name(LabelKind::Category, id));
    let tags = torrent
        .tags
        .iter()
        .filter_map(|&id| labels.name(LabelKind::Tag, id));
    let names: Vec<_> = category.into_iter().chain(tags).collect();
    (!names.is_empty()).then(|| names.join(" \u{b7} "))
}

/// Finds which part of `old` to replace, and with how many items, to get `new`.
fn difference(old: &[i64], new: &[i64]) -> Option<(Range<usize>, usize)> {
    if old == new {
        return None;
    }
    let same = |(one, other): &(&i64, &i64)| one == other;
    let start = old.iter().zip(new).take_while(same).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(same)
        .count();
    Some((start..old.len() - end, new.len() - end - start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_part_of_the_list_that_changed() {
        assert_eq!(difference(&[1, 2, 3], &[1, 2, 3]), None);
        assert_eq!(difference(&[1, 2, 3], &[1, 3]), Some((1..2, 0)));
        assert_eq!(difference(&[1, 3], &[1, 2, 3]), Some((1..1, 1)));
        assert_eq!(difference(&[1, 2], &[1, 2, 3]), Some((2..2, 1)));
        assert_eq!(difference(&[1, 2, 3], &[]), Some((0..3, 0)));
        assert_eq!(difference(&[1, 1], &[1]), Some((1..2, 0)));
    }
}
