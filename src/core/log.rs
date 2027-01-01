//! What happened to a torrent since the app started.

use crate::libtorrent::{Event, EventKind};
use jiff::ZonedDateTime;
use std::{collections::VecDeque, sync::Arc};

/// Older entries make room for new ones, so that a tracker that keeps failing can't fill the memory.
const MAX_ENTRIES: usize = 200;

#[derive(Debug)]
pub struct LogEntry {
    pub time: ZonedDateTime,
    pub text: String,
}

/// A torrent's log, oldest entry first. Entries are shared with the interface instead of copied.
#[derive(Default)]
pub struct Log {
    entries: VecDeque<Arc<LogEntry>>,
}

impl Log {
    /// Adds a line with the current time.
    pub fn add(&mut self, text: String) {
        if self.entries.len() == MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(Arc::new(LogEntry {
            time: ZonedDateTime::now(),
            text,
        }));
    }

    /// Returns all entries, oldest first.
    pub fn entries(&self) -> Vec<Arc<LogEntry>> {
        self.entries.iter().cloned().collect()
    }
}

/// Words an event for the log.
pub fn describe(event: &Event) -> String {
    let Event {
        kind,
        subject,
        reason,
        ..
    } = event;
    match *kind {
        EventKind::Checked => "Checked the files".to_owned(),
        EventKind::Resumed => "Resumed".to_owned(),
        EventKind::Paused => "Paused".to_owned(),
        EventKind::DetailsReceived => "Got the torrent's details from a peer".to_owned(),
        EventKind::Finished => "Finished downloading".to_owned(),
        EventKind::TrackerFailed => format!("Tracker {subject} didn't respond: {reason}"),
        EventKind::PieceFailed => "Downloaded a damaged piece. We'll download it again.".to_owned(),
        _ => format!("Stopped: {reason}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_newest_entries() {
        let mut log = Log::default();
        for number in 0..=MAX_ENTRIES {
            log.add(number.to_string());
        }

        let entries = log.entries();

        assert_eq!(entries.len(), MAX_ENTRIES);
        assert_eq!(entries[0].text, "1");
        assert_eq!(entries[MAX_ENTRIES - 1].text, MAX_ENTRIES.to_string());
    }
}
