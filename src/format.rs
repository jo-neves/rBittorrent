//! Numbers and names as the user reads them, in the window and the terminal.

use crate::{
    core::Torrent,
    libtorrent::{State, TorrentStatus},
};

/// Names a torrent. A magnet link doesn't have to include a name.
pub fn name(status: &TorrentStatus) -> &str {
    match status.name.as_str() {
        "" => "Unnamed torrent",
        name => name,
    }
}

/// Formats a speed with a unit that keeps it short.
pub fn speed(bytes_per_second: i32) -> String {
    let speed = f64::from(bytes_per_second);
    // From here on, one decimal would round up to 1000.0 kB/s.
    if speed < 999_950. {
        format!("{:.1} kB/s", speed / 1e3)
    } else {
        format!("{:.1} MB/s", speed / 1e6)
    }
}

/// Formats a number of bytes with a unit that keeps it short.
pub fn size(bytes: i64) -> String {
    const UNITS: [(i64, &str); 4] = [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1_000, "kB"),
    ];
    let Some((unit, name)) = UNITS.into_iter().find(|&(unit, _)| bytes >= unit) else {
        return format!("{bytes} B");
    };
    // Whole numbers, because a large size doesn't fit a float exactly.
    format!("{}.{} {name}", bytes / unit, bytes % unit * 10 / unit)
}

/// Returns how much of `wanted` is done. Rounds down, so that 100 always means complete. Before the
/// size is known, it is 0.
pub fn percent(done: i64, wanted: i64) -> u8 {
    done.saturating_mul(100)
        .checked_div(wanted)
        .and_then(|percent| u8::try_from(percent.clamp(0, 100)).ok())
        .unwrap_or(0)
}

/// Returns how much was given back for each byte received. Files that were already there when the
/// torrent was added count as received, since nothing was downloaded for them.
#[allow(clippy::cast_precision_loss)] // Two decimals don't need every byte.
pub fn ratio(uploaded: i64, downloaded: i64, done: i64) -> String {
    let received = if downloaded > 0 { downloaded } else { done };
    if received == 0 {
        return "0.00".to_owned();
    }
    format!("{:.2}", uploaded as f64 / received as f64)
}

/// Describes what a torrent is doing.
pub fn state(status: &TorrentStatus) -> String {
    match status.state {
        _ if !status.error.is_empty() => format!("stopped: {}", status.error),
        _ if status.paused => "paused".to_owned(),
        State::FetchingDetails => "getting details".to_owned(),
        State::Downloading => "downloading".to_owned(),
        State::Seeding => "seeding".to_owned(),
        _ => "checking files".to_owned(),
    }
}

/// Counts connected peers.
pub fn peers(count: i32) -> String {
    match count {
        1 => "1 peer".to_owned(),
        count => format!("{count} peers"),
    }
}

/// Counts torrents.
pub fn torrents(count: usize) -> String {
    match count {
        1 => "1 torrent".to_owned(),
        count => format!("{count} torrents"),
    }
}

/// Summarises a torrent's progress and transfers on one line.
pub fn summary(torrent: &Torrent) -> String {
    let status = &torrent.status;
    let progress = match (status.wanted, status.state) {
        // A torrent is complete if the user skips all of its files.
        (0, State::Seeding) => "No files selected".to_owned(),
        (0, _) => "Size unknown".to_owned(),
        (wanted, _) => format!("{}% of {}", percent(status.done, wanted), size(wanted)),
    };
    format!(
        "{progress} \u{b7} {} \u{b7} {} down \u{b7} {} up \u{b7} {}",
        state(status),
        speed(status.download_rate),
        speed(status.upload_rate),
        peers(status.peers)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_unit_that_keeps_sizes_short() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1_000), "1.0 kB");
        assert_eq!(size(1_550_000), "1.5 MB");
        assert_eq!(size(4_700_000_000), "4.7 GB");
        assert_eq!(size(i64::MAX), "9223372.0 TB");
    }

    #[test]
    fn picks_a_unit_that_keeps_speeds_short() {
        assert_eq!(speed(0), "0.0 kB/s");
        assert_eq!(speed(999_949), "999.9 kB/s");
        assert_eq!(speed(999_950), "1.0 MB/s");
        assert_eq!(speed(1_250_000), "1.2 MB/s");
    }

    #[test]
    fn compares_uploads_with_what_was_received() {
        assert_eq!(ratio(0, 0, 0), "0.00");
        assert_eq!(ratio(150, 100, 100), "1.50");
        assert_eq!(ratio(50, 0, 100), "0.50");
    }

    #[test]
    fn tells_skipped_files_from_an_unknown_size() {
        let mut torrent = Torrent {
            status: TorrentStatus {
                id: 1,
                name: "film".into(),
                state: State::FetchingDetails,
                paused: false,
                error: String::new(),
                done: 0,
                wanted: 0,
                download_rate: 0,
                upload_rate: 0,
                peers: 0,
            },
            category: None,
            tags: Vec::new(),
        };
        assert!(summary(&torrent).starts_with("Size unknown"));

        torrent.status.state = State::Seeding;
        assert!(summary(&torrent).starts_with("No files selected"));
    }

    #[test]
    fn says_100_percent_only_when_complete() {
        assert_eq!(percent(999, 1_000), 99);
        assert_eq!(percent(1_000, 1_000), 100);
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(i64::MAX, 1), 100);
    }
}
