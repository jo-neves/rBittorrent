//! The filters on the left: all torrents, categories and tags.

use super::{
    element,
    labels::{ask_for_name, ask_to_delete, new_button},
    library::Library,
};
use crate::core::{Label, LabelKind, Torrent};
use gpui_kit::{
    AnyElement, App, Entity, IntoElement, RenderOnce, Role, SharedString, TestSupportExt, Window,
    component::{
        ActiveTheme, IconName, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        menu::{DropdownMenu, PopupMenuItem},
        scroll::ScrollableElement,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::rc::Rc;

/// Which torrents the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Label(LabelKind, i64),
}

impl Filter {
    /// Checks if the list shows a torrent.
    pub fn matches(self, torrent: &Torrent) -> bool {
        match self {
            Self::All => true,
            Self::Label(LabelKind::Category, id) => torrent.category == Some(id),
            Self::Label(LabelKind::Tag, id) => torrent.tags.contains(&id),
        }
    }
}

/// Called when the user picks another filter.
pub type PickFilter = Rc<dyn Fn(Filter, &mut App)>;

#[derive(IntoElement)]
pub struct Sidebar {
    pub library: Entity<Library>,
    pub current: Filter,
    pub pick: PickFilter,
}

impl RenderOnce for Sidebar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (background, border, text) = (
            theme.sidebar,
            theme.sidebar_border,
            theme.sidebar_foreground,
        );
        div()
            .id("sidebar")
            .w(px(220.))
            .h_full()
            .flex_none()
            .bg(background)
            .border_r_1()
            .border_color(border)
            .text_color(text)
            .child(
                v_flex()
                    .p_2()
                    .gap_4()
                    .child(self.filter("All torrents".into(), Filter::All, None, cx))
                    .child(self.labels("Categories", LabelKind::Category, cx))
                    .child(self.labels("Tags", LabelKind::Tag, cx)),
            )
            .overflow_y_scrollbar()
    }
}

impl Sidebar {
    /// A heading with a button to create a label, and all labels of one kind.
    fn labels(&self, title: &'static str, kind: LabelKind, cx: &App) -> impl IntoElement + use<> {
        let id = match kind {
            LabelKind::Category => "new-category",
            LabelKind::Tag => "new-tag",
        };
        let labels = self.library.read(cx).labels.of(kind).to_vec();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .pl_2()
                    .justify_between()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(title)
                    .child(
                        new_button(&self.library, id, kind)
                            .icon(IconName::Plus)
                            .accessibility_label(format!("New {}", kind.noun()))
                            .tooltip(format!("New {}", kind.noun())),
                    ),
            )
            .children(labels.into_iter().map(|label| {
                let menu = self.label_menu(kind, label.clone());
                let filter = Filter::Label(kind, label.id);
                self.filter(label.name.into(), filter, Some(menu), cx)
            }))
    }

    /// A button that shows only some torrents, and says how many those are.
    fn filter(
        &self,
        name: SharedString,
        filter: Filter,
        menu: Option<AnyElement>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let id = match filter {
            Filter::All => "all-torrents".into(),
            Filter::Label(LabelKind::Category, id) => element("category", id),
            Filter::Label(LabelKind::Tag, id) => element("tag", id),
        };
        let torrents = &self.library.read(cx).torrents;
        let count = torrents
            .iter()
            .filter(|torrent| filter.matches(torrent))
            .count();
        let selected = self.current == filter;
        let pick = Rc::clone(&self.pick);
        let theme = cx.theme();
        let (chosen, muted, radius) = (theme.sidebar_accent, theme.muted_foreground, theme.radius);
        h_flex()
            .gap_1()
            .rounded(radius)
            .when(selected, |row| row.bg(chosen))
            .hover(|row| row.bg(chosen))
            .child(
                h_flex()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(format!("{name}, {}", crate::format::torrents(count)))
                    .aria_selected(selected)
                    .test_support()
                    .tab_index(0)
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .text_sm()
                    .cursor_pointer()
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(div().text_color(muted).child(count.to_string()))
                    .on_click(move |_, _, cx| pick(filter, cx)),
            )
            .children(menu)
    }

    fn label_menu(&self, kind: LabelKind, label: Label) -> AnyElement {
        let library = self.library.clone();
        let id = match kind {
            LabelKind::Category => element("category-menu", label.id),
            LabelKind::Tag => element("tag-menu", label.id),
        };
        Button::new(id)
            .xsmall()
            .ghost()
            .icon(IconName::Ellipsis)
            .accessibility_label(format!("Change {}", label.name))
            .dropdown_menu(move |menu, _, _| {
                let (to_rename, to_delete) = (library.clone(), library.clone());
                let (renamed, deleted) = (label.clone(), label.clone());
                menu.item(PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
                    ask_for_name(&to_rename, kind, Some(renamed.clone()), window, cx);
                }))
                .item(
                    PopupMenuItem::new("Delete")
                        .danger()
                        .on_click(move |_, window, cx| {
                            ask_to_delete(&to_delete, kind, &deleted, window, cx);
                        }),
                )
            })
            .into_any_element()
    }
}
