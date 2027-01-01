//! The GPUI interface.

use gpui_kit::{
    App, Bounds, Context, IntoElement, Render, Role, SharedString, TestSupportExt, TitlebarOptions,
    Window, WindowBounds, WindowOptions, component::ActiveTheme, div, prelude::*, px, size,
};

const EMPTY_LIST: &str = "No torrents yet";

/// The main window. It shows an empty list until torrents can be added.
struct MainWindow {
    versions: SharedString,
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .id("empty-list")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(EMPTY_LIST)
                    .text_xl()
                    .child(EMPTY_LIST),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.versions.clone()),
            )
    }
}

/// Runs the interface until the main window closes. `versions` is shown to help with bug reports.
pub fn run(versions: String) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            open_main_window(versions.into(), cx);
        });
}

fn open_main_window(versions: SharedString, cx: &mut App) {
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
        // Linux desktops use this to find the icon in rbittorrent.desktop.
        app_id: Some("rbittorrent".into()),
        ..Default::default()
    };
    let window = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| MainWindow { versions }));
    cx.spawn(async move |_| {
        if let Err(error) = window.await {
            eprintln!(
                "We couldn't open the main window: {error:#}. Update your graphics driver, then open rBittorrent again."
            );
            // Quitting normally would report success to whatever started the app.
            std::process::exit(1);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, test::TestWindowExt};

    #[gpui_kit::test]
    async fn shows_an_empty_list(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, _) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                    cx.new(|_| MainWindow {
                        versions: "test".into(),
                    })
                })
            })
            .await
            .unwrap();

        let label = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("empty-list").label().map(str::to_owned)
            })
            .unwrap();

        assert_eq!(label.as_deref(), Some("No torrents yet"));
    }
}
