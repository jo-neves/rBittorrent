//! A torrent's recent speeds, for its chart.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How far back the chart goes.
pub const SPEED_SECONDS: u16 = 300;

/// The speeds at one moment, in bytes per second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Speeds {
    pub download: i32,
    pub upload: i32,
}

/// Remembers when speeds changed. libtorrent only reports changes, so a steady speed costs nothing.
#[derive(Default)]
pub struct SpeedHistory {
    changes: VecDeque<(Instant, Speeds)>,
}

impl SpeedHistory {
    /// Notes the speeds from `now` on, and forgets what is too old to show.
    pub fn record(&mut self, now: Instant, speeds: Speeds) {
        if self.changes.back().is_some_and(|&(_, last)| last == speeds) {
            return;
        }
        self.changes.push_back((now, speeds));
        // The newest change before the chart's start stays: it is the speed the chart starts with.
        while self
            .changes
            .get(1)
            .is_some_and(|&(at, _)| now.duration_since(at) >= chart_length())
        {
            self.changes.pop_front();
        }
    }

    /// Returns the speeds of each second up to `now`, oldest first.
    pub fn per_second(&self, now: Instant) -> Vec<Speeds> {
        let mut changes = self.changes.iter().peekable();
        let mut current = Speeds::default();
        (0..=SPEED_SECONDS)
            .rev()
            .map(|seconds_ago| {
                let age = Duration::from_secs(seconds_ago.into());
                while let Some((_, speeds)) =
                    changes.next_if(|&&(at, _)| now.duration_since(at) >= age)
                {
                    current = *speeds;
                }
                current
            })
            .collect()
    }
}

fn chart_length() -> Duration {
    Duration::from_secs(SPEED_SECONDS.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speeds(download: i32) -> Speeds {
        Speeds {
            download,
            upload: 0,
        }
    }

    #[test]
    fn repeats_a_speed_until_it_changes() {
        let start = Instant::now();
        let mut history = SpeedHistory::default();
        history.record(start, speeds(5));
        history.record(start + Duration::from_secs(3), speeds(9));

        let seconds = history.per_second(start + Duration::from_secs(4));

        let length = seconds.len();
        assert_eq!(length, usize::from(SPEED_SECONDS) + 1);
        let recent: Vec<_> = seconds[length - 6..]
            .iter()
            .map(|speeds| speeds.download)
            .collect();
        assert_eq!(recent, [0, 5, 5, 5, 9, 9]);
    }

    #[test]
    fn forgets_speeds_that_are_too_old_to_show() {
        let start = Instant::now();
        let mut history = SpeedHistory::default();
        for second in 0..2_000 {
            let at = start + Duration::from_secs(second);
            history.record(at, speeds(i32::try_from(second).unwrap()));
        }

        assert!(history.changes.len() <= usize::from(SPEED_SECONDS) + 1);
        let seconds = history.per_second(start + Duration::from_secs(1_999));
        assert_eq!(seconds[0].download, 1_699);
    }
}
