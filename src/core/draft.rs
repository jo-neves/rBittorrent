//! A torrent that the user picked but hasn't added yet.

use super::{priority::Priority, settings};
use crate::libtorrent::{self, ParsedTorrent, TorrentFile};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{self, Path},
};

/// Far above any real `.torrent` file. Keeps a video picked by mistake from filling the memory.
const MAX_TORRENT_FILE: u64 = 100_000_000;

/// A magnet link or `.torrent` file that was read and is valid.
pub struct Draft {
    source: Source,
    /// Empty if a magnet link doesn't include it.
    pub name: String,
    files: Vec<TorrentFile>,
}

enum Source {
    Magnet(String),
    /// What was in the file, so that adding uses exactly what the user saw.
    File(Vec<u8>),
}

impl Draft {
    /// Reads a magnet link, or the `.torrent` file at a path.
    pub fn read(source: &str) -> Result<Self> {
        let source = if is_magnet_link(source) {
            Source::Magnet(source.to_owned())
        } else {
            Source::File(read_torrent_file(source)?)
        };
        // Only adding needs a real folder.
        let torrent = source.parse("", &[])?;
        Ok(Self {
            source,
            name: torrent.name,
            files: torrent.files,
        })
    }

    /// Returns the torrent's files. There are none for magnet links, whose files are only known
    /// after a peer sends the details.
    pub fn files(&self) -> Option<&[TorrentFile]> {
        (!self.files.is_empty()).then_some(&self.files)
    }

    /// Returns the torrent, ready to download into `folder`. Files missing from `priorities` are
    /// normal; the others are named by their position in the torrent.
    pub(super) fn parse(
        &self,
        folder: &Path,
        priorities: &BTreeMap<i32, Priority>,
    ) -> Result<ParsedTorrent> {
        // libtorrent would read a relative folder from wherever the app is started next time.
        let folder = path::absolute(folder).context("We couldn't find the download folder")?;
        let length = priorities
            .last_key_value()
            .map_or(0, |(&position, _)| position + 1);
        let levels: Vec<_> = (0..length)
            .map(|position| priorities.get(&position).unwrap_or(&Priority::Normal))
            .map(|priority| priority.level())
            .collect();
        self.source.parse(settings::text(&folder)?, &levels)
    }
}

impl Source {
    fn parse(&self, folder: &str, levels: &[u8]) -> Result<ParsedTorrent> {
        match self {
            Self::Magnet(link) => libtorrent::parse_magnet_link(link, folder)
                .context("This magnet link isn't valid. Copy the whole link and try again"),
            Self::File(file) => libtorrent::parse_torrent_file(file, folder, levels)
                .context("This isn't a valid .torrent file. Try downloading it again"),
        }
    }
}

/// Tells a magnet link from the path of a file.
pub fn is_magnet_link(source: &str) -> bool {
    source
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("magnet:"))
}

/// Reads a file, unless it is too big to be a `.torrent` file.
fn read_torrent_file(path: &str) -> Result<Vec<u8>> {
    let could_not_open = || format!("We couldn't open {path}");
    let mut reader = File::open(path)
        .with_context(could_not_open)?
        .take(MAX_TORRENT_FILE);
    let mut file = Vec::new();
    reader.read_to_end(&mut file).with_context(could_not_open)?;
    ensure!(
        reader.limit() > 0,
        "{path} is too big to be a .torrent file. Choose another file."
    );
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn refuses_files_that_are_too_big() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("video.mkv");
        File::create(&path)
            .unwrap()
            .set_len(MAX_TORRENT_FILE)
            .unwrap();

        let error = read_torrent_file(path.to_str().unwrap()).unwrap_err();

        assert!(error.to_string().contains("too big"), "{error}");
    }
}
