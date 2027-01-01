//! The problem report: the user checks it here, then copies or saves it. Nothing is sent.

use super::{library::show_problem, picker_problem};
use crate::core::{BadEnding, Report, Reporter};
use gpui_kit::{
    App, ClipboardItem, Context, Entity, IntoElement, Render, Role, Window,
    component::{
        ActiveTheme, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Textarea, TextareaState},
        notification::Notification,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::sync::Arc;

const FILE_NAME: &str = "rbittorrent-report.md";

/// Makes the button that opens the report.
pub fn button(reporter: &Arc<Reporter>) -> Button {
    let reporter = Arc::clone(reporter);
    Button::new("view-report")
        .label("View report")
        .on_click(move |_, window, cx| open(&reporter, window, cx))
}

/// Tells the user how the app ended last time, and offers the report.
pub fn show_bad_ending(
    ending: BadEnding,
    reporter: Arc<Reporter>,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, text) = match ending {
        BadEnding::Crashed => (
            "rBittorrent crashed last time",
            "We made a report on your computer. Nothing was sent. You can check it, then add it to a bug report.",
        ),
        BadEnding::Stopped => (
            "rBittorrent didn't close properly last time",
            "Your system may have ended it. If this keeps happening, add a report to a bug report. Nothing was sent.",
        ),
    };
    window.push_notification(
        Notification::warning(text)
            .title(title)
            .autohide(false)
            .action(move |_, _, _| button(&reporter)),
        cx,
    );
}

/// Reads the report in the background, then shows it in a dialog.
fn open(reporter: &Arc<Reporter>, window: &mut Window, cx: &mut App) {
    let reporter = Arc::clone(reporter);
    let report = cx.background_spawn(async move {
        let report = reporter.report()?;
        let for_issue = report.for_issue();
        anyhow::Ok((report, for_issue))
    });
    window
        .spawn(cx, async move |cx| {
            let report = report.await;
            // Fails only if the window closed meanwhile.
            let _ = cx.update(|window, cx| match report {
                Ok((report, for_issue)) => show(report, for_issue, window, cx),
                Err(error) => {
                    tracing::error!("{error:#}");
                    show_problem(format!("{error:#}"), window, cx);
                }
            });
        })
        .detach();
}

fn show(report: Report, for_issue: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ReportView {
        text: cx.new(|cx| TextareaState::new(window, cx).default_value(for_issue.clone())),
        report,
        for_issue,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Report a problem")
            .w(px(720.))
            .child(view.clone())
    });
}

struct ReportView {
    report: Report,
    /// What is shown and copied.
    for_issue: String,
    text: Entity<TextareaState>,
}

impl ReportView {
    fn copy(&self, window: &mut Window, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.for_issue.clone()));
        window.push_notification(Notification::success("Report copied"), cx);
    }

    /// Asks where the whole report should go, and writes it there.
    fn save(&self, window: &mut Window, cx: &mut App) {
        let folder = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let path = cx.prompt_for_new_path(&folder, Some(FILE_NAME));
        let text = self.report.whole();
        window
            .spawn(cx, async move |cx| {
                let result = match path.await {
                    Ok(Ok(Some(path))) => {
                        let written = cx
                            .background_spawn(async move { std::fs::write(path, text) })
                            .await;
                        written.map_err(|error| {
                            format!("We couldn't save the report: {error}. Try another folder.")
                        })
                    }
                    // The user changed their mind, or the app is closing.
                    Ok(Ok(None)) | Err(_) => return,
                    Ok(Err(error)) => Err(picker_problem(&error, "Copy the report instead.")),
                };
                // Fails only if the window closed meanwhile.
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => window.push_notification(Notification::success("Report saved"), cx),
                    Err(problem) => {
                        tracing::error!("{problem}");
                        show_problem(problem, window, cx);
                    }
                });
            })
            .detach();
    }
}

impl Render for ReportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(
                "Check the text, then paste it into a GitHub issue. Issues are public. We leave out names, links, addresses, and folders.",
            )
            .child(
                Textarea::new(&self.text)
                    .readonly(true)
                    .role(Role::MultilineTextInput)
                    .aria_label("Report")
                    .h(px(360.))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs(),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("A saved report can have older log lines that don't fit here."),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("save-report")
                            .label("Save report")
                            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx))),
                    )
                    .child(
                        Button::new("copy-report")
                            .primary()
                            .label("Copy report")
                            .on_click(cx.listener(|view, _, window, cx| view.copy(window, cx))),
                    ),
            )
    }
}
