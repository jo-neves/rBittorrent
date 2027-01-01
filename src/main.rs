//! rBittorrent, a desktop `BitTorrent` client.
// Without this, Windows opens a console next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod libtorrent;

fn main() {
    let versions = versions(&libtorrent::libtorrent_version());
    // `args` would panic on a file name that is not valid Unicode.
    if std::env::args_os().skip(1).any(|arg| arg == "--version") {
        println!("{versions}");
        return;
    }
    app::run(versions);
}

/// Names the app and engine versions, for bug reports and `--version`.
fn versions(libtorrent: &str) -> String {
    format!(
        "rBittorrent {} (libtorrent {libtorrent})",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_name_the_app_and_the_engine() {
        let expected = concat!(
            "rBittorrent ",
            env!("CARGO_PKG_VERSION"),
            " (libtorrent 2.0.16.0)"
        );
        assert_eq!(versions("2.0.16.0"), expected);
    }
}
