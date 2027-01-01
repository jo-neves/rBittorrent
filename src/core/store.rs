//! The database that remembers torrents between runs.

use super::labels::{Label, LabelKind, Labels};
use crate::libtorrent::{ParsedTorrent, ResumeData};
use anyhow::{Context, Error, Result, anyhow};
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};
use std::{collections::BTreeMap, fs, path::Path, time::Duration};
use ulid::Ulid;

/// Each step upgrades a database from the version before it. The number of steps that ran is written
/// into the database. Never change a step after its release: databases that ran it won't run it again.
const UPGRADES: [&str; 2] = [TORRENTS, LABELS_AND_SETTINGS];
// AUTOINCREMENT keeps ids from being used again: progress of a removed torrent can still arrive.
const TORRENTS: &str = "
CREATE TABLE torrents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    info_hash_v1 BLOB UNIQUE CHECK (length(info_hash_v1) = 20),
    info_hash_v2 BLOB UNIQUE CHECK (length(info_hash_v2) = 32),
    resume_data BLOB NOT NULL,
    CHECK (info_hash_v1 IS NOT NULL OR info_hash_v2 IS NOT NULL)
) STRICT;";
const LABELS_AND_SETTINGS: &str = "
CREATE TABLE categories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
) STRICT;
CREATE TABLE tags (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
) STRICT;
ALTER TABLE torrents ADD COLUMN category_id INTEGER REFERENCES categories (id) ON DELETE SET NULL;
CREATE INDEX torrents_category_id ON torrents (category_id);
CREATE TABLE torrent_tags (
    torrent_id INTEGER NOT NULL REFERENCES torrents (id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    PRIMARY KEY (torrent_id, tag_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX torrent_tags_tag_id ON torrent_tags (tag_id);
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;";
const ADD_TAG: &str = "INSERT OR IGNORE INTO torrent_tags (torrent_id, tag_id) VALUES (?1, ?2)";

/// A torrent as it was last saved.
pub struct StoredTorrent {
    pub id: i64,
    pub name: String,
    pub resume_data: Vec<u8>,
    pub category: Option<i64>,
    /// Sorted.
    pub tags: Vec<i64>,
}

/// The open database. Only one `Store` can have it open, so two running apps can't write to the
/// same files.
pub struct Store {
    connection: Connection,
}

impl Store {
    /// Opens the database, and creates it the first time.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)
                .with_context(|| format!("We couldn't create the folder {}", folder.display()))?;
        }
        let connection = Self::connect(path).map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy) => {
                anyhow!("rBittorrent is already running. Close it, then try again.")
            }
            _ => Error::new(error).context(format!("We couldn't open {}", path.display())),
        })?;
        let mut store = Self { connection };
        store.upgrade()?;
        Ok(store)
    }

    /// Opens the file and locks it until the connection closes, even if the app is killed.
    fn connect(path: &Path) -> rusqlite::Result<Connection> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::ZERO)?;
        connection.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        // Without this, SQLite ignores what ON DELETE says.
        connection.pragma_update(None, "foreign_keys", true)?;
        // SQLite only takes the lock when it first needs it.
        connection
            .transaction_with_behavior(TransactionBehavior::Exclusive)?
            .commit()?;
        Ok(connection)
    }

    /// Creates what is missing in a new or older database, and refuses one from a later version.
    fn upgrade(&mut self) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let version: usize =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let steps = UPGRADES.get(version..).context(
            "Your torrents were saved by a newer version of rBittorrent. Install the latest version to open them.",
        )?;
        for step in steps {
            transaction.execute_batch(step)?;
        }
        if !steps.is_empty() {
            transaction.pragma_update(None, "user_version", UPGRADES.len())?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Saves a new torrent with its labels and returns its id. Ids are never used again.
    pub fn insert(
        &mut self,
        torrent: &ParsedTorrent,
        category: Option<i64>,
        tags: &[i64],
    ) -> Result<i64> {
        let transaction = self.connection.transaction()?;
        transaction
            .execute(
                "INSERT INTO torrents (guid, name, info_hash_v1, info_hash_v2, resume_data, category_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    Ulid::generate().to_string(),
                    torrent.name,
                    hash(&torrent.info_hash_v1),
                    hash(&torrent.info_hash_v2),
                    torrent.resume_data,
                    category
                ],
            )
            .map_err(|error| match error.sqlite_extended_error_code() {
                Some(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE) => {
                    anyhow!("You already added this torrent.")
                }
                _ => Error::new(error).context("We couldn't save the torrent"),
            })?;
        let id = transaction.last_insert_rowid();
        for tag in tags {
            transaction
                .execute(ADD_TAG, [id, *tag])
                .context("We couldn't save the torrent's tags")?;
        }
        transaction.commit()?;
        Ok(id)
    }

    /// Returns every torrent, oldest first.
    pub fn torrents(&self) -> Result<Vec<StoredTorrent>> {
        self.read_torrents()
            .context("We couldn't read your saved torrents")
    }

    fn read_torrents(&self) -> rusqlite::Result<Vec<StoredTorrent>> {
        let mut tags = BTreeMap::<i64, Vec<i64>>::new();
        let mut statement = self
            .connection
            .prepare("SELECT torrent_id, tag_id FROM torrent_tags ORDER BY torrent_id, tag_id")?;
        for row in statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
            let (torrent, tag) = row?;
            tags.entry(torrent).or_default().push(tag);
        }
        self.connection
            .prepare("SELECT id, name, resume_data, category_id FROM torrents ORDER BY id")?
            .query_map([], |row| {
                let id = row.get(0)?;
                Ok(StoredTorrent {
                    id,
                    name: row.get(1)?,
                    resume_data: row.get(2)?,
                    category: row.get(3)?,
                    tags: tags.remove(&id).unwrap_or_default(),
                })
            })?
            .collect()
    }

    /// Returns all categories and tags.
    pub fn labels(&self) -> Result<Labels> {
        Ok(Labels {
            categories: self.labels_of(LabelKind::Category)?,
            tags: self.labels_of(LabelKind::Tag)?,
        })
    }

    /// Returns all categories or tags, sorted by name.
    fn labels_of(&self, kind: LabelKind) -> Result<Vec<Label>> {
        let query = match kind {
            LabelKind::Category => "SELECT id, name FROM categories ORDER BY name",
            LabelKind::Tag => "SELECT id, name FROM tags ORDER BY name",
        };
        self.connection
            .prepare(query)?
            .query_map([], |row| {
                Ok(Label {
                    id: row.get(0)?,
                    name: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()
            .context("We couldn't read your categories and tags")
    }

    /// Saves a new category or tag and returns its id.
    pub fn create_label(&self, kind: LabelKind, name: &str) -> Result<i64> {
        let insert = match kind {
            LabelKind::Category => "INSERT INTO categories (guid, name) VALUES (?1, ?2)",
            LabelKind::Tag => "INSERT INTO tags (guid, name) VALUES (?1, ?2)",
        };
        self.connection
            .execute(insert, params![Ulid::generate().to_string(), name])
            .map_err(|error| label_error(error, kind, name))?;
        Ok(self.connection.last_insert_rowid())
    }

    /// Renames a category or tag, unless another one already has the name.
    pub fn rename_label(&self, kind: LabelKind, id: i64, name: &str) -> Result<()> {
        let update = match kind {
            LabelKind::Category => "UPDATE categories SET name = ?2 WHERE id = ?1",
            LabelKind::Tag => "UPDATE tags SET name = ?2 WHERE id = ?1",
        };
        self.connection
            .execute(update, params![id, name])
            .map_err(|error| label_error(error, kind, name))?;
        Ok(())
    }

    /// Deletes a category or tag, and takes it off its torrents.
    pub fn delete_label(&self, kind: LabelKind, id: i64) -> Result<()> {
        let delete = match kind {
            LabelKind::Category => "DELETE FROM categories WHERE id = ?1",
            LabelKind::Tag => "DELETE FROM tags WHERE id = ?1",
        };
        self.connection
            .execute(delete, [id])
            .with_context(|| format!("We couldn't delete the {}", kind.noun()))?;
        Ok(())
    }

    /// Puts a torrent in a category, or in none.
    pub fn set_category(&self, torrent: i64, category: Option<i64>) -> Result<()> {
        self.connection
            .execute(
                "UPDATE torrents SET category_id = ?2 WHERE id = ?1",
                params![torrent, category],
            )
            .context("We couldn't change the category")?;
        Ok(())
    }

    /// Adds a tag to a torrent, or takes it off.
    pub fn set_tag(&self, torrent: i64, tag: i64, tagged: bool) -> Result<()> {
        let change = if tagged {
            ADD_TAG
        } else {
            "DELETE FROM torrent_tags WHERE torrent_id = ?1 AND tag_id = ?2"
        };
        self.connection
            .execute(change, [torrent, tag])
            .context("We couldn't change the tags")?;
        Ok(())
    }

    /// Returns a setting, if it was ever saved.
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.connection
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .context("We couldn't read your settings")
    }

    /// Saves settings, each as a key and a value. Either all of them are saved or none.
    pub fn save_settings(&mut self, settings: &[(&str, &str)]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        for setting in settings {
            transaction
                .execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    *setting,
                )
                .context("We couldn't save your settings")?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Saves the progress of several torrents. Skips the ones that were removed meanwhile.
    pub fn save<'a>(
        &mut self,
        resume_data: impl IntoIterator<Item = &'a ResumeData>,
    ) -> Result<()> {
        // One transaction, because each one waits for the disk.
        let transaction = self.connection.transaction()?;
        {
            let mut update = transaction
                .prepare_cached("UPDATE torrents SET name = ?2, resume_data = ?3 WHERE id = ?1")?;
            // Another torrent can already have the new hash. That must not stop progress from being saved.
            let mut update_hashes = transaction.prepare_cached(
                "UPDATE OR IGNORE torrents SET info_hash_v1 = ?2, info_hash_v2 = ?3
                 WHERE id = ?1 AND (info_hash_v1 IS NOT ?2 OR info_hash_v2 IS NOT ?3)",
            )?;
            for torrent in resume_data {
                update.execute(params![torrent.id, torrent.name, torrent.data])?;
                update_hashes.execute(params![
                    torrent.id,
                    hash(&torrent.info_hash_v1),
                    hash(&torrent.info_hash_v2)
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Makes every change fail, like a full disk does.
    #[cfg(test)]
    pub fn set_read_only(&self, read_only: bool) {
        self.connection
            .pragma_update(None, "query_only", read_only)
            .unwrap();
    }

    /// Forgets a torrent.
    pub fn remove(&self, id: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM torrents WHERE id = ?1", [id])
            .context("We couldn't remove the torrent")?;
        Ok(())
    }
}

/// Explains why a category or tag couldn't be created or renamed.
fn label_error(error: rusqlite::Error, kind: LabelKind, name: &str) -> Error {
    let noun = kind.noun();
    if error.sqlite_extended_error_code() == Some(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE) {
        return anyhow!("You already have a {noun} called {name}. Choose another name.");
    }
    // Not above: that one is for the user to solve, and has the name.
    tracing::error!("We couldn't save a {noun}: {error}");
    Error::new(error).context(format!("We couldn't save the {noun}"))
}

/// Turns a missing hash into `NULL`, so that it isn't compared with other missing ones.
fn hash(bytes: &[u8]) -> Option<&[u8]> {
    (!bytes.is_empty()).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn torrent(name: &str, v1: &[u8], v2: &[u8]) -> ParsedTorrent {
        ParsedTorrent {
            name: name.into(),
            info_hash_v1: v1.into(),
            info_hash_v2: v2.into(),
            resume_data: vec![1],
            files: Vec::new(),
        }
    }

    fn progress(id: i64, name: &str, data: &[u8]) -> ResumeData {
        ResumeData {
            id,
            name: name.into(),
            info_hash_v1: vec![1; 20],
            info_hash_v2: vec![2; 32],
            data: data.into(),
        }
    }

    fn open(folder: &TempDir) -> Store {
        Store::open(&folder.path().join("new folder/torrents.db")).unwrap()
    }

    #[test]
    fn keeps_the_latest_progress_after_reopening() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let first = store
            .insert(&torrent("first", &[1; 20], &[]), None, &[])
            .unwrap();
        let second = store
            .insert(&torrent("second", &[], &[2; 32]), None, &[])
            .unwrap();
        store.save(&[progress(second, "renamed", &[5, 6])]).unwrap();
        drop(store);

        let saved: Vec<_> = open(&folder)
            .torrents()
            .unwrap()
            .into_iter()
            .map(|torrent| (torrent.id, torrent.name, torrent.resume_data))
            .collect();

        let expected = [
            (first, "first".to_owned(), vec![1]),
            (second, "renamed".to_owned(), vec![5, 6]),
        ];
        assert_eq!(saved, expected);
    }

    #[test]
    fn refuses_a_torrent_that_shares_either_hash() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        store
            .insert(&torrent("both", &[1; 20], &[2; 32]), None, &[])
            .unwrap();

        for same in [torrent("v1", &[1; 20], &[]), torrent("v2", &[], &[2; 32])] {
            let error = store.insert(&same, None, &[]).unwrap_err();
            assert_eq!(error.to_string(), "You already added this torrent.");
        }
    }

    #[test]
    fn learns_the_second_hash_of_a_magnet_link() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let id = store
            .insert(&torrent("link", &[1; 20], &[]), None, &[])
            .unwrap();
        store.save(&[progress(id, "both", &[5])]).unwrap();

        let error = store
            .insert(&torrent("v2", &[], &[2; 32]), None, &[])
            .unwrap_err();

        assert_eq!(error.to_string(), "You already added this torrent.");
    }

    #[test]
    fn saves_progress_even_if_another_torrent_has_the_second_hash() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let id = store
            .insert(&torrent("v1", &[1; 20], &[]), None, &[])
            .unwrap();
        store
            .insert(&torrent("v2", &[], &[2; 32]), None, &[])
            .unwrap();

        store.save(&[progress(id, "both", &[5])]).unwrap();

        assert_eq!(store.torrents().unwrap()[0].resume_data, [5]);
    }

    #[test]
    fn never_reuses_an_id_or_revives_a_removed_torrent() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let removed = store
            .insert(&torrent("removed", &[1; 20], &[]), None, &[])
            .unwrap();
        store.remove(removed).unwrap();
        // Progress that was already on its way when the torrent was removed.
        store.save(&[progress(removed, "removed", &[9])]).unwrap();
        assert!(store.torrents().unwrap().is_empty());

        let added = store
            .insert(&torrent("added", &[1; 20], &[]), None, &[])
            .unwrap();

        assert_ne!(added, removed);
    }

    #[test]
    fn opens_only_once_at_a_time() {
        let folder = TempDir::new().unwrap();
        let _store = open(&folder);

        let error = Store::open(&folder.path().join("new folder/torrents.db"))
            .err()
            .unwrap();

        assert_eq!(
            error.to_string(),
            "rBittorrent is already running. Close it, then try again."
        );
    }

    #[test]
    fn refuses_a_database_from_a_newer_version() {
        let folder = TempDir::new().unwrap();
        let store = open(&folder);
        store
            .connection
            .pragma_update(None, "user_version", 99)
            .unwrap();
        drop(store);

        let error = Store::open(&folder.path().join("new folder/torrents.db"))
            .err()
            .unwrap();

        assert!(error.to_string().contains("newer version"), "{error}");
    }

    #[test]
    fn upgrades_a_database_from_the_first_version() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("torrents.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(TORRENTS).unwrap();
        old.pragma_update(None, "user_version", 1).unwrap();
        old.execute(
            "INSERT INTO torrents (guid, name, info_hash_v1, resume_data) VALUES ('a', 'old', ?1, x'01')",
            [vec![1_u8; 20]],
        )
        .unwrap();
        drop(old);

        let store = Store::open(&path).unwrap();

        let category = store.create_label(LabelKind::Category, "Films").unwrap();
        store.set_category(1, Some(category)).unwrap();
        let torrents = store.torrents().unwrap();
        assert_eq!(torrents[0].name, "old");
        assert_eq!(torrents[0].category, Some(category));
    }

    #[test]
    fn keeps_labels_after_reopening() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let films = store.create_label(LabelKind::Category, "Films").unwrap();
        let new = store.create_label(LabelKind::Tag, "new").unwrap();
        let old = store.create_label(LabelKind::Tag, "Old").unwrap();
        let film = torrent("film", &[1; 20], &[]);
        let id = store.insert(&film, Some(films), &[new]).unwrap();
        store.set_tag(id, old, true).unwrap();
        store.set_tag(id, old, true).unwrap();
        store.set_tag(id, new, false).unwrap();
        drop(store);

        let store = open(&folder);

        let saved = &store.torrents().unwrap()[0];
        assert_eq!((saved.category, &saved.tags[..]), (Some(films), &[old][..]));
        let names: Vec<_> = store
            .labels_of(LabelKind::Tag)
            .unwrap()
            .into_iter()
            .map(|label| label.name)
            .collect();
        assert_eq!(names, ["new", "Old"]);
    }

    #[test]
    fn deleting_a_label_keeps_its_torrents() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let category = store.create_label(LabelKind::Category, "Films").unwrap();
        let tag = store.create_label(LabelKind::Tag, "new").unwrap();
        let film = torrent("film", &[1; 20], &[]);
        store.insert(&film, Some(category), &[tag]).unwrap();

        store.delete_label(LabelKind::Category, category).unwrap();
        store.delete_label(LabelKind::Tag, tag).unwrap();

        let torrents = store.torrents().unwrap();
        assert_eq!(torrents.len(), 1);
        assert_eq!(torrents[0].category, None);
        assert_eq!(torrents[0].tags, [0_i64; 0]);
    }

    #[test]
    fn refuses_a_label_name_that_is_taken() {
        let folder = TempDir::new().unwrap();
        let store = open(&folder);
        store.create_label(LabelKind::Tag, "new").unwrap();
        let old = store.create_label(LabelKind::Tag, "old").unwrap();
        // Categories and tags don't share names.
        store.create_label(LabelKind::Category, "new").unwrap();

        let expected = "You already have a tag called NEW. Choose another name.";
        let error = store.create_label(LabelKind::Tag, "NEW").unwrap_err();
        assert_eq!(error.to_string(), expected);
        let error = store.rename_label(LabelKind::Tag, old, "NEW").unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
}
