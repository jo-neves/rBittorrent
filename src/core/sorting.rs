//! Sorts torrents with categories and tags.

use super::{
    downloads::Downloads,
    labels::{LabelKind, Labels},
    store::Store,
};
use anyhow::{Result, ensure};

impl Downloads {
    /// Returns all categories and tags.
    pub fn labels(&self) -> Labels {
        self.shared.labels.lock().clone()
    }

    /// Adds a category or tag and returns its id.
    pub fn create_label(&self, kind: LabelKind, name: &str) -> Result<i64> {
        let name = checked_name(kind, name)?;
        self.change_labels(|store| store.create_label(kind, name))
    }

    /// Renames a category or tag, unless another one already has the name.
    pub fn rename_label(&self, kind: LabelKind, id: i64, name: &str) -> Result<()> {
        let name = checked_name(kind, name)?;
        self.change_labels(|store| store.rename_label(kind, id, name))
    }

    /// Deletes a category or tag. Its torrents stay, without it.
    pub fn delete_label(&self, kind: LabelKind, id: i64) -> Result<()> {
        self.change_labels(|store| store.delete_label(kind, id))?;
        for entry in self.shared.torrents.lock().values_mut() {
            let torrent = &mut entry.torrent;
            match kind {
                LabelKind::Category => torrent.category = torrent.category.filter(|&it| it != id),
                LabelKind::Tag => torrent.tags.retain(|&tag| tag != id),
            }
        }
        self.shared.changed();
        Ok(())
    }

    /// Puts a torrent in a category, or in none.
    pub fn set_category(&self, torrent: i64, category: Option<i64>) -> Result<()> {
        self.check_exists(torrent)?;
        self.shared.store.lock().set_category(torrent, category)?;
        if let Some(entry) = self.shared.torrents.lock().get_mut(&torrent) {
            entry.torrent.category = category;
        }
        self.shared.changed();
        Ok(())
    }

    /// Adds a tag to a torrent, or takes it off.
    pub fn set_tag(&self, torrent: i64, tag: i64, tagged: bool) -> Result<()> {
        self.check_exists(torrent)?;
        self.shared.store.lock().set_tag(torrent, tag, tagged)?;
        if let Some(entry) = self.shared.torrents.lock().get_mut(&torrent) {
            let tags = &mut entry.torrent.tags;
            tags.retain(|&it| it != tag);
            if tagged {
                tags.push(tag);
                tags.sort_unstable();
            }
        }
        self.shared.changed();
        Ok(())
    }

    /// Changes the saved labels, then reads them back for the interface.
    fn change_labels<T>(&self, change: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        let store = self.shared.store.lock();
        let result = change(&store)?;
        *self.shared.labels.lock() = store.labels()?;
        drop(store);
        self.shared.changed();
        Ok(result)
    }
}

/// Returns a name without the spaces around it, or explains why it can't be used.
fn checked_name(kind: LabelKind, name: &str) -> Result<&str> {
    let name = name.trim();
    ensure!(!name.is_empty(), "Enter a name for the {}.", kind.noun());
    Ok(name)
}
