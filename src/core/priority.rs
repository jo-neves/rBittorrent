//! Which files of a torrent to download, and in what order.

/// How much a file matters. libtorrent knows eight levels; these are the ones worth choosing from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Skip,
    Low,
    Normal,
    High,
}

impl Priority {
    pub const ALL: [Self; 4] = [Self::High, Self::Normal, Self::Low, Self::Skip];

    /// Returns libtorrent's level for this priority.
    pub fn level(self) -> u8 {
        match self {
            Self::Skip => 0,
            Self::Low => 1,
            Self::Normal => 4,
            Self::High => 7,
        }
    }

    /// Finds the closest priority. Magnet links and other clients can set any level.
    pub fn from_level(level: u8) -> Self {
        match level {
            0 => Self::Skip,
            1..=3 => Self::Low,
            4 => Self::Normal,
            _ => Self::High,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_the_trip_through_libtorrent() {
        for priority in Priority::ALL {
            assert_eq!(Priority::from_level(priority.level()), priority);
        }
    }
}
