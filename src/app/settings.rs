//! The dialog with the settings of the whole app. Each change is saved right away.

use super::{
    folder_field,
    library::{Library, run},
    pick_folder, report, theme,
};
use crate::core::{Reporter, Settings, Theme};
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Subscription, Window,
    component::{ActiveTheme, WindowExt, radio::RadioGroup, v_flex},
    div,
    prelude::*,
    px,
};
use std::sync::Arc;

/// Opens the dialog.
pub fn open(
    library: &Entity<Library>,
    reporter: &Arc<Reporter>,
    window: &mut Window,
    cx: &mut App,
) {
    let library = library.clone();
    let reporter = Arc::clone(reporter);
    let form = cx.new(|cx| SettingsForm {
        _changes: cx.observe(&library, |_, _, cx| cx.notify()),
        library,
        reporter,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title("Settings").w(px(480.)).child(form.clone())
    });
}

struct SettingsForm {
    library: Entity<Library>,
    reporter: Arc<Reporter>,
    _changes: Subscription,
}

impl SettingsForm {
    /// Saves one change. The interface follows once it is saved.
    fn change(
        &self,
        window: &mut Window,
        cx: &mut App,
        change: impl FnOnce(&mut Settings) + Send + 'static,
    ) {
        run(&self.library, window, cx, |downloads| {
            let mut settings = downloads.settings();
            change(&mut settings);
            downloads.save_settings(settings)
        });
    }
}

impl Render for SettingsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = &self.library.read(cx).settings;
        let muted = cx.theme().muted_foreground;
        let heading = |text: &'static str| div().text_sm().text_color(muted).child(text);
        let selected = Theme::ALL.iter().position(|&theme| theme == settings.theme);
        v_flex()
            .gap_5()
            .child(
                v_flex().gap_2().child(heading("Theme")).child(
                    RadioGroup::horizontal("theme")
                        .children(Theme::ALL.map(theme::name))
                        .selected_index(selected)
                        .on_change(cx.listener(|form, &index: &usize, window, cx| {
                            form.change(window, cx, move |settings| {
                                settings.theme = Theme::ALL[index];
                            });
                        })),
                ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(heading("Download folder"))
                    .child(folder_field(
                        "choose-download-folder",
                        &settings.folder,
                        cx.listener(|_, _, window, cx| {
                            pick_folder(window, cx, |form: &mut Self, folder, window, cx| {
                                form.change(window, cx, |settings| settings.folder = folder);
                            });
                        }),
                    )),
            )
            .child(
                v_flex()
                    .gap_2()
                    .items_start()
                    .child(heading("Report a problem"))
                    .child(
                        div()
                            .text_sm()
                            .child("See what the app recorded on your computer. Nothing is sent."),
                    )
                    .child(report::button(&self.reporter)),
            )
    }
}
