mod entry;

pub use entry::{CacheEntry, CoverKey};

use crate::Error;
use crate::config::{MAX_CACHE_BYTES, MAX_CACHE_ENTRIES};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Arc, Mutex};

const DB_NAME: &str = "covers.sqlite3";

#[derive(Debug, Clone)]
pub struct CoverCache {
    file: std::path::PathBuf,
    write_gate: Arc<Mutex<()>>,
}

impl CoverCache {
    pub fn open(data_dir: &Path) -> Result<Self, Error> {
        let file = data_dir.join(DB_NAME);
        std::fs::create_dir_all(data_dir)?;
        let conn = Connection::open(&file)?;
        Self::init(&conn)?;
        Ok(Self {
            file,
            write_gate: Arc::new(Mutex::new(())),
        })
    }

    fn init(conn: &Connection) -> Result<(), Error> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS covers (
                key TEXT PRIMARY KEY,
                url TEXT,
                created INTEGER NOT NULL,
                modified INTEGER NOT NULL
            );",
        )?;
        Ok(())
    }

    fn prune(&self, conn: &Connection) -> Result<(), Error> {
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM covers", [], |row| row.get(0))?;
        if count >= MAX_CACHE_ENTRIES {
            conn.execute(
                "DELETE FROM covers WHERE rowid IN (
                    SELECT rowid FROM covers ORDER BY modified ASC LIMIT ?1
                )",
                params![count - MAX_CACHE_ENTRIES / 2],
            )?;
        }
        let bytes: i64 = conn
            .query_row(
                "SELECT SUM(LENGTH(COALESCE(url, ''))) FROM covers",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if bytes >= MAX_CACHE_BYTES {
            conn.execute(
                "DELETE FROM covers WHERE rowid IN (
                    SELECT rowid FROM covers ORDER BY modified ASC LIMIT 100
                )",
                [],
            )?;
        }
        Ok(())
    }

    pub fn get(&self, key: &CoverKey) -> Result<Option<CacheEntry>, Error> {
        let _guard = self.write_gate.lock().unwrap();
        let conn = Connection::open(&self.file)?;
        conn.query_row(
            "SELECT url, created, modified FROM covers WHERE key = ?1",
            params![key.to_storage_key()],
            |row| {
                Ok(CacheEntry {
                    url: row.get(0)?,
                    created: row.get(1)?,
                    modified: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn set(&self, key: &CoverKey, entry: &CacheEntry) -> Result<(), Error> {
        let _guard = self.write_gate.lock().unwrap();
        let conn = Connection::open(&self.file)?;
        self.prune(&conn)?;
        conn.execute(
            "INSERT OR REPLACE INTO covers (key, url, created, modified) VALUES (?1, ?2, ?3, ?4)",
            params![
                key.to_storage_key(),
                entry.url,
                entry.created,
                entry.modified
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_round_trips_a_url_and_forgets_unknown_keys() -> Result<(), Error> {
        let dir = tempfile::tempdir().unwrap();
        let cache = CoverCache::open(dir.path())?;
        let key = CoverKey::new(
            "Weird Fishes",
            "Radiohead",
            Some("In Rainbows"),
            Some(200_000),
        );
        assert!(cache.get(&key)?.is_none());
        let entry = CacheEntry::new(Some("https://coverartarchive.org/release/x/front".into()));
        cache.set(&key, &entry)?;
        let loaded = cache.get(&key)?.expect("cached entry");
        assert_eq!(loaded.url, entry.url);
        assert!(!loaded.is_expired(std::time::Duration::from_secs(60)));
        Ok(())
    }

    #[test]
    fn keys_are_stable_and_ignore_case_and_punctuation() {
        let a = CoverKey::new("Weird Fishes / Arpeggi", "Radiohead", None, None);
        let b = CoverKey::new("weird fishes  arpeggi", "RADIOHEAD", None, None);
        assert_eq!(a.to_storage_key(), b.to_storage_key());
        assert_eq!(CoverKey::from_storage_key(&a.to_storage_key()), Some(a));
    }
}
