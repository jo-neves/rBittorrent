//! Controls downloads with typed commands, until the main window can do it.

use crate::{
    core::Downloads,
    libtorrent::{State, TorrentStatus},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{BufRead, ErrorKind, Write},
    path::Path,
};

const HELP: &str = "\
add <magnet link or .torrent file>   Start a download
list                                 Show all torrents
pause <number>                       Pause a torrent
resume <number>                      Continue a torrent
remove <number>                      Remove a torrent and keep its files
delete <number>                      Remove a torrent and delete its files
quit                                 Save and close";

/// Runs commands from `input` until `quit` or its end. New downloads go into `folder`.
pub fn run(
    downloads: &Downloads,
    folder: &Path,
    input: impl BufRead,
    output: &mut impl Write,
) -> Result<()> {
    writeln!(output, "{HELP}\n\nDownloads go to {}.", folder.display())?;
    for line in input.lines() {
        let line = match line {
            Err(error) if error.kind() == ErrorKind::InvalidData => {
                writeln!(
                    output,
                    "We can't read this line, because it isn't valid text. If it names a file, rename the file and try again."
                )?;
                continue;
            }
            line => line?,
        };
        let line = line.trim();
        if line == "quit" {
            break;
        }
        if line.is_empty() {
            continue;
        }
        match execute(downloads, folder, line) {
            Ok(answer) => writeln!(output, "{answer}")?,
            Err(error) => writeln!(output, "{}", printable(&format!("{error:#}")))?,
        }
    }
    writeln!(output, "Saving your progress\u{2026}")?;
    Ok(())
}

/// Runs one command and returns what to tell the user.
fn execute(downloads: &Downloads, folder: &Path, line: &str) -> Result<String> {
    let (command, argument) = line.split_once(' ').unwrap_or((line, ""));
    let number = || {
        argument
            .trim()
            .parse::<i64>()
            .with_context(|| format!("Add the torrent's number, like: {command} 1"))
    };
    Ok(match command {
        "help" => HELP.to_owned(),
        "add" => {
            let source = unquote(argument.trim());
            ensure!(
                !source.is_empty(),
                "Add a magnet link or .torrent file, like: add film.torrent"
            );
            let id = downloads.add(source, folder)?;
            format!("Added torrent {id}.")
        }
        "list" => list(&downloads.torrents()),
        "pause" => {
            let id = number()?;
            downloads.pause(id)?;
            format!("Paused torrent {id}.")
        }
        "resume" => {
            let id = number()?;
            downloads.resume(id)?;
            format!("Resumed torrent {id}.")
        }
        "remove" => {
            let id = number()?;
            downloads.remove(id, false)?;
            format!("Removed torrent {id}. Its files are still on your disk.")
        }
        "delete" => {
            let id = number()?;
            downloads.remove(id, true)?;
            format!("Removed torrent {id} and its files.")
        }
        _ => bail!("There's no command \"{command}\". Type help to see them all."),
    })
}

/// Replaces control characters. Names come from strangers, and could send commands to the terminal.
pub fn printable(text: &str) -> String {
    text.replace(char::is_control, "\u{FFFD}")
}

/// Removes the quotes that terminals put around a dropped file.
fn unquote(text: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|&quote| text.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(text)
}

/// Describes every torrent, one per line.
fn list(torrents: &[TorrentStatus]) -> String {
    if torrents.is_empty() {
        return "No torrents yet. Add one with: add <magnet link or .torrent file>".to_owned();
    }
    let lines: Vec<_> = torrents.iter().map(describe).collect();
    lines.join("\n")
}

/// Describes one torrent on one line.
fn describe(torrent: &TorrentStatus) -> String {
    let name = match torrent.name.as_str() {
        "" => "Unnamed torrent",
        name => name,
    };
    // Rounds down, so that 100% always means complete. Before the size is known, it is 0.
    let percent = (torrent.done * 100)
        .checked_div(torrent.wanted)
        .unwrap_or(0);
    let state = match torrent.state {
        _ if !torrent.error.is_empty() => format!("stopped: {}", torrent.error),
        _ if torrent.paused => "paused".to_owned(),
        State::FetchingDetails => "getting details".to_owned(),
        State::Downloading => "downloading".to_owned(),
        State::Seeding => "seeding".to_owned(),
        _ => "checking files".to_owned(),
    };
    let peers = match torrent.peers {
        1 => "1 peer".to_owned(),
        count => format!("{count} peers"),
    };
    printable(&format!(
        "{}  {name}  {percent}%  {state}  {} down  {} up  {peers}",
        torrent.id,
        speed(torrent.download_rate),
        speed(torrent.upload_rate)
    ))
}

/// Formats a speed with a unit that keeps it short.
fn speed(bytes_per_second: i32) -> String {
    let speed = f64::from(bytes_per_second);
    if speed < 1e6 {
        format!("{:.1} kB/s", speed / 1e3)
    } else {
        format!("{:.1} MB/s", speed / 1e6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libtorrent::Config;
    use std::time::Duration;
    use tempfile::TempDir;

    const MAGNET: &str =
        "magnet:?xt=urn:btih:abababababababababababababababababababab&dn=Some%20film";

    fn session(root: &TempDir, commands: impl AsRef<[u8]>) -> String {
        let config = Config {
            listen: "127.0.0.1:0".into(),
            dht_nodes: String::new(),
            use_local_network: false,
            save_interval: Duration::from_secs(1),
        };
        let downloads =
            Downloads::start(&root.path().join("torrents.db"), &config, |_| {}).unwrap();
        let mut output = Vec::new();
        run(&downloads, root.path(), commands.as_ref(), &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn manages_torrents_by_number() {
        let root = TempDir::new().unwrap();
        let output = session(&root, format!("add \"{MAGNET}\"\nlist\npause 1\n"));
        assert!(output.contains("Added torrent 1."), "{output}");
        assert!(output.contains("Some film"), "{output}");
        assert!(output.contains("Paused torrent 1."), "{output}");

        let output = session(&root, "resume 1\nremove 1\nlist\n");
        assert!(output.contains("Resumed torrent 1."), "{output}");
        assert!(output.contains("Removed torrent 1. Its files are still on your disk."));
        assert!(output.contains("No torrents yet."), "{output}");
    }

    #[test]
    fn explains_mistakes_and_goes_on() {
        let root = TempDir::new().unwrap();
        let output = session(&root, "dance\n\npause\npause x\npause 4\nquit\nlist\n");
        assert!(output.contains("There's no command \"dance\"."), "{output}");
        let hint = "Add the torrent's number, like: pause 1";
        assert_eq!(output.matches(hint).count(), 2, "{output}");
        assert!(output.contains("There's no torrent 4."), "{output}");
        // Nothing runs after `quit`.
        assert!(!output.contains("No torrents yet."), "{output}");
    }

    #[test]
    fn goes_on_after_a_line_that_is_not_text() {
        let root = TempDir::new().unwrap();
        let output = session(&root, b"add \xff.torrent\nadd\nlist\n");
        assert!(output.contains("it isn't valid text"), "{output}");
        assert!(
            output.contains("Add a magnet link or .torrent file, like:"),
            "{output}"
        );
        assert!(output.contains("No torrents yet."), "{output}");
    }

    #[test]
    fn hides_control_characters_in_names() {
        let root = TempDir::new().unwrap();
        let link = MAGNET.replace("Some%20film", "a%1b%5d0%3bb%0ac");
        let output = session(&root, format!("add {link}\nlist\n"));
        assert!(output.contains("a\u{FFFD}]0;b\u{FFFD}c"), "{output}");
        assert!(!output.contains('\u{1b}'), "{output}");
    }

    #[test]
    fn describes_a_torrent_on_one_line() {
        let mut torrent = TorrentStatus {
            id: 3,
            name: "Some film".into(),
            state: State::Downloading,
            paused: false,
            error: String::new(),
            done: 999,
            wanted: 1000,
            download_rate: 1_250_000,
            upload_rate: 900,
            peers: 1,
        };
        let line = "3  Some film  99%  downloading  1.2 MB/s down  0.9 kB/s up  1 peer";
        assert_eq!(describe(&torrent), line);

        torrent.paused = true;
        assert!(describe(&torrent).contains("  paused  "));
        torrent.error = "No space left on device".into();
        assert!(describe(&torrent).contains("  stopped: No space left on device  "));

        torrent.name = String::new();
        torrent.wanted = 0;
        assert!(describe(&torrent).starts_with("3  Unnamed torrent  0%  "));
    }
}
