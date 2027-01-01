//! Controls to create, rename, delete and pick categories and tags.

use super::library::{Library, run};
use crate::core::{Label, LabelKind, Labels};
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, Role, SharedString, TestSupportExt,
    Window,
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        dialog::{DialogButtonProps, DialogId},
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::rc::Rc;

/// Asks for the name of a new category or tag, or for a new name if there is a `label`.
pub fn ask_for_name(
    library: &Entity<Library>,
    kind: LabelKind,
    label: Option<Label>,
    window: &mut Window,
    cx: &mut App,
) {
    let (action, button) = match label {
        Some(_) => ("Rename", "Rename"),
        None => ("New", "Create"),
    };
    let title: SharedString = format!("{action} {}", kind.noun()).into();
    let library = library.clone();
    let form = cx.new(|cx| NameForm::new(library, kind, label, button, window, cx));
    let content = form.clone();
    let dialog = window.open_dialog(cx, move |dialog, _, _| {
        let confirmed = content.clone();
        dialog
            .title(title.clone())
            .w(px(400.))
            .child(content.clone())
            // For the Enter key. The form closes the dialog itself, once the name is saved.
            .on_ok(move |_, window, cx| {
                confirmed.update(cx, |form, cx| form.save(window, cx));
                false
            })
    });
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.name.update(cx, |name, cx| name.focus(window, cx));
    });
}

/// Asks before deleting a category or tag.
pub fn ask_to_delete(
    library: &Entity<Library>,
    kind: LabelKind,
    label: &Label,
    window: &mut Window,
    cx: &mut App,
) {
    let library = library.clone();
    let noun = kind.noun();
    let id = label.id;
    let title: SharedString = format!("Delete {}?", label.name).into();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let library = library.clone();
        dialog
            .title(title.clone())
            .description(format!(
                "Your torrents stay in the list, without this {noun}."
            ))
            .button_props(
                DialogButtonProps::default()
                    .ok_text(format!("Delete {noun}"))
                    .ok_variant(ButtonVariant::Danger)
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        run(&library, window, cx, move |downloads| {
                            downloads.delete_label(kind, id)
                        });
                        true
                    }),
            )
    });
}

struct NameForm {
    library: Entity<Library>,
    kind: LabelKind,
    /// The label to rename. `None` creates one.
    label: Option<i64>,
    button: &'static str,
    name: Entity<InputState>,
    error: Option<SharedString>,
    saving: bool,
    dialog: Option<DialogId>,
}

impl NameForm {
    fn new(
        library: Entity<Library>,
        kind: LabelKind,
        label: Option<Label>,
        button: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = label.as_ref().map(|label| label.id);
        let current = label.map_or_else(String::new, |label| label.name);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(current));
        Self {
            library,
            kind,
            label: id,
            button,
            name,
            error: None,
            saving: false,
            dialog: None,
        }
    }

    /// Saves the name and closes the dialog, or shows what is wrong with the name.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        cx.notify();
        let (kind, label) = (self.kind, self.label);
        let name = self.name.read(cx).value();
        let job = self.library.update(cx, |library, cx| {
            library.run(cx, move |downloads| match label {
                Some(id) => downloads.rename_label(kind, id, &name),
                None => downloads.create_label(kind, &name).map(drop),
            })
        });
        cx.spawn_in(window, async move |form, cx| {
            let result = job.await;
            // Fails only if the dialog closed meanwhile.
            let _ = form.update_in(cx, |form, window, cx| {
                form.saving = false;
                match result {
                    Ok(()) => close(form.dialog, window, cx),
                    Err(error) => form.error = Some(format!("{error:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for NameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.dialog;
        v_flex()
            .gap_3()
            .child(
                Input::new(&self.name)
                    .id("label-name")
                    .aria_label(format!("Name of the {}", self.kind.noun())),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| problem("label-problem", error, cx)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-label")
                            .label("Cancel")
                            .on_click(move |_, window, cx| close(dialog, window, cx)),
                    )
                    .child(
                        Button::new("save-label")
                            .primary()
                            .label(self.button)
                            .disabled(self.saving)
                            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx))),
                    ),
            )
    }
}

/// Explains what is wrong with a form.
pub fn problem(id: &'static str, text: SharedString, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .role(Role::Alert)
        .test_support()
        .aria_label(text.clone())
        .text_sm()
        .text_color(cx.theme().danger)
        .child(text)
}

/// Closes a dialog, which may not be the one in front.
pub fn close(dialog: Option<DialogId>, window: &mut Window, cx: &mut App) {
    if let Some(dialog) = dialog {
        window.close_dialog_by_id(dialog, cx);
    }
}

/// Opens the form for a new category or tag.
pub fn new_button(library: &Entity<Library>, id: &'static str, kind: LabelKind) -> Button {
    let library = library.clone();
    Button::new(id)
        .small()
        .ghost()
        .on_click(move |_, window, cx| {
            ask_for_name(&library, kind, None, window, cx);
        })
}

/// A menu to put something in one category, or in none.
pub fn category_picker(
    library: &Entity<Library>,
    labels: &Labels,
    current: Option<i64>,
    pick: impl Fn(Option<i64>, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let name = current
        .and_then(|id| labels.name(LabelKind::Category, id))
        .unwrap_or("No category")
        .to_owned();
    let categories = labels.categories.clone();
    let pick = Rc::new(pick);
    h_flex()
        .gap_2()
        .child(
            Button::new("category")
                .small()
                .outline()
                .dropdown_caret(true)
                .accessibility_label(format!("Category: {name}"))
                .label(name)
                .dropdown_menu(move |menu, _, _| {
                    let none = std::iter::once((None, "No category".to_owned()));
                    let all = categories
                        .iter()
                        .map(|category| (Some(category.id), category.name.clone()));
                    none.chain(all).fold(menu, |menu, (id, name)| {
                        let pick = Rc::clone(&pick);
                        menu.item(
                            PopupMenuItem::new(name)
                                .checked(id == current)
                                .on_click(move |_, window, cx| pick(id, window, cx)),
                        )
                    })
                }),
        )
        .child(new_button(library, "add-category", LabelKind::Category).label("New category"))
        .into_any_element()
}

/// A checkbox for every tag.
pub fn tag_picker(
    library: &Entity<Library>,
    labels: &Labels,
    chosen: &[i64],
    change: impl Fn(i64, bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let change = Rc::new(change);
    h_flex()
        .flex_wrap()
        .gap_3()
        .children(labels.tags.iter().map(|tag| {
            let change = Rc::clone(&change);
            let id = tag.id;
            Checkbox::new(super::element("tag", id))
                .label(tag.name.clone())
                .checked(chosen.contains(&id))
                .on_change(move |&chosen, window, cx| change(id, chosen, window, cx))
        }))
        .child(new_button(library, "add-tag", LabelKind::Tag).label("New tag"))
        .into_any_element()
}
