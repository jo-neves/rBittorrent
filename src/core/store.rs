//! The database that remembers torrents between runs.

use crate::libtorrent::{ParsedTorrent, ResumeData};
use anyhow::{Context, Error, Result, anyhow, ensure};
use rusqlite::{Connection, ErrorCode, TransactionBehavior, params};
use std::{fs, path::Path, time::Duration};
use ulid::Ulid;

/// Written into the database, so that a later version knows what to upgrade.
const SCHEMA_VERSION: i64 = 1;
// AUTOINCREMENT keeps ids from being used again: progress of a removed torrent can still arrive.
const SCHEMA: &str = "
CREATE TABLE torrents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    info_hash_v1 BLOB UNIQUE CHECK (length(info_hash_v1) = 20),
    info_hash_v2 BLOB UNIQUE CHECK (length(info_hash_v2) = 32),
    resume_data BLOB NOT NULL,
    CHECK (info_hash_v1 IS NOT NULL OR info_hash_v2 IS NOT NULL)
) STRICT;";

/// A torrent as it was last saved.
pub struct StoredTorrent {
    pub id: i64,
    pub name: String,
    pub resume_data: Vec<u8>,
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
        store.create_schema()?;
        Ok(store)
    }

    /// Opens the file and locks it until the connection closes, even if the app is killed.
    fn connect(path: &Path) -> rusqlite::Result<Connection> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::ZERO)?;
        connection.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        // SQLite only takes the lock when it first needs it.
        connection
            .transaction_with_behavior(TransactionBehavior::Exclusive)?
            .commit()?;
        Ok(connection)
    }

    /// Creates the table in a new database, and refuses one from a later version.
    fn create_schema(&mut self) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version <= SCHEMA_VERSION,
            "Your torrents were saved by a newer version of rBittorrent. Install the latest version to open them."
        );
        if version == 0 {
            transaction.execute_batch(SCHEMA)?;
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Saves a new torrent and returns its id. Ids are never used again.
    pub fn insert(&self, torrent: &ParsedTorrent) -> Result<i64> {
        self.connection
            .execute(
                "INSERT INTO torrents (guid, name, info_hash_v1, info_hash_v2, resume_data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    Ulid::generate().to_string(),
                    torrent.name,
                    hash(&torrent.info_hash_v1),
                    hash(&torrent.info_hash_v2),
                    torrent.resume_data
                ],
            )
            .map_err(|error| match error.sqlite_extended_error_code() {
                Some(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE) => {
                    anyhow!("You already added this torrent.")
                }
                _ => Error::new(error).context("We couldn't save the torrent"),
            })?;
        Ok(self.connection.last_insert_rowid())
    }

    /// Returns every torrent, oldest first.
    pub fn torrents(&self) -> Result<Vec<StoredTorrent>> {
        self.connection
            .prepare("SELECT id, name, resume_data FROM torrents ORDER BY id")?
            .query_map([], |row| {
                Ok(StoredTorrent {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    resume_data: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()
            .context("We couldn't read your saved torrents")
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
        let first = store.insert(&torrent("first", &[1; 20], &[])).unwrap();
        let second = store.insert(&torrent("second", &[], &[2; 32])).unwrap();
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
        let store = open(&folder);
        store.insert(&torrent("both", &[1; 20], &[2; 32])).unwrap();

        for same in [torrent("v1", &[1; 20], &[]), torrent("v2", &[], &[2; 32])] {
            let error = store.insert(&same).unwrap_err();
            assert_eq!(error.to_string(), "You already added this torrent.");
        }
    }

    #[test]
    fn learns_the_second_hash_of_a_magnet_link() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let id = store.insert(&torrent("link", &[1; 20], &[])).unwrap();
        store.save(&[progress(id, "both", &[5])]).unwrap();

        let error = store.insert(&torrent("v2", &[], &[2; 32])).unwrap_err();

        assert_eq!(error.to_string(), "You already added this torrent.");
    }

    #[test]
    fn saves_progress_even_if_another_torrent_has_the_second_hash() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let id = store.insert(&torrent("v1", &[1; 20], &[])).unwrap();
        store.insert(&torrent("v2", &[], &[2; 32])).unwrap();

        store.save(&[progress(id, "both", &[5])]).unwrap();

        assert_eq!(store.torrents().unwrap()[0].resume_data, [5]);
    }

    #[test]
    fn never_reuses_an_id_or_revives_a_removed_torrent() {
        let folder = TempDir::new().unwrap();
        let mut store = open(&folder);
        let removed = store.insert(&torrent("removed", &[1; 20], &[])).unwrap();
        store.remove(removed).unwrap();
        // Progress that was already on its way when the torrent was removed.
        store.save(&[progress(removed, "removed", &[9])]).unwrap();
        assert!(store.torrents().unwrap().is_empty());

        let added = store.insert(&torrent("added", &[1; 20], &[])).unwrap();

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
}
