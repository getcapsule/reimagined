use crate::{Document, Error, Freshness, Mode, ProviderId, Track, TrackKey, normalize};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_ENTRIES: i64 = 2000;
const MAX_BYTES: i64 = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Cache {
    file: PathBuf,
    epoch: Arc<AtomicU64>,
    write_gate: Arc<Mutex<()>>,
}

#[derive(Debug)]
pub struct CacheEntry {
    pub document: Option<Document>,
    pub freshness: Freshness,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Preferences {
    pub mode: Mode,
    pub sources: Vec<SourcePreference>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourcePreference {
    pub id: ProviderId,
    pub enabled: bool,
}

impl Cache {
    pub(crate) fn generation(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }
    pub(crate) fn invalidate_pending(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }
    pub fn open(directory: &Path) -> Result<Self, Error> {
        std::fs::create_dir_all(directory)?;
        let cache = Self {
            file: directory.join("lyrics.sqlite3"),
            epoch: Arc::default(),
            write_gate: Arc::default(),
        };
        cache.connect()?.execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS responses(
                track TEXT NOT NULL, provider TEXT NOT NULL, fingerprint TEXT NOT NULL,
                payload TEXT NOT NULL, expires INTEGER NOT NULL, accessed INTEGER NOT NULL,
                PRIMARY KEY(track,provider,fingerprint));
            CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY CHECK(id=1), payload TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS offsets(track TEXT PRIMARY KEY, ms INTEGER NOT NULL);")?;
        Ok(cache)
    }

    fn connect(&self) -> Result<Connection, Error> {
        let db = Connection::open(&self.file)?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        Ok(db)
    }

    pub fn lookup(
        &self,
        track: &str,
        provider: &ProviderId,
        fingerprint: &str,
        now: u64,
    ) -> Result<Option<CacheEntry>, Error> {
        let mut db = self.connect()?;
        let tx = db.transaction()?;
        let row:Option<(String,i64)> = tx.query_row("SELECT payload,expires FROM responses WHERE track=? AND provider=? AND fingerprint=?",params![track,provider.as_str(),fingerprint],|row|Ok((row.get(0)?,row.get(1)?))).optional()?;
        let Some((payload, expires)) = row else {
            return Ok(None);
        };
        let document: Option<Document> = serde_json::from_str(&payload)?;
        let freshness = if i128::from(now) < i128::from(expires) {
            Freshness::Fresh
        } else {
            Freshness::Stale
        };
        tx.execute("UPDATE responses SET accessed=(SELECT coalesce(max(accessed),0)+1 FROM responses) WHERE track=? AND provider=? AND fingerprint=?",params![track,provider.as_str(),fingerprint])?;
        tx.commit()?;
        if document.is_none() && freshness == Freshness::Stale {
            return Ok(None);
        }
        Ok(Some(CacheEntry {
            document,
            freshness,
        }))
    }

    pub fn store(
        &self,
        track: &str,
        provider: &ProviderId,
        fingerprint: &str,
        document: Option<&Document>,
        now: u64,
    ) -> Result<(), Error> {
        self.store_generation(
            track,
            provider,
            fingerprint,
            document,
            now,
            self.generation(),
        )
    }

    pub(crate) fn store_generation(
        &self,
        track: &str,
        provider: &ProviderId,
        fingerprint: &str,
        document: Option<&Document>,
        now: u64,
        generation: u64,
    ) -> Result<(), Error> {
        let _guard = self.write_gate.lock().map_err(|_| Error::StorageTask)?;
        if generation != self.generation() {
            return Ok(());
        }
        let payload = serde_json::to_string(&document)?;
        if payload.len() > crate::http::MAX_RESPONSE_BYTES {
            return Err(Error::TooLarge);
        }
        let lifetime = if document.is_some() {
            7 * 86400
        } else {
            15 * 60
        };
        let expires = i64::try_from(now.saturating_add(lifetime)).unwrap_or(i64::MAX);
        let mut db = self.connect()?;
        let tx = db.transaction()?;
        tx.execute("INSERT OR REPLACE INTO responses(track,provider,fingerprint,payload,expires,accessed) VALUES(?,?,?,?,?,(SELECT coalesce(max(accessed),0)+1 FROM responses))",params![track,provider.as_str(),fingerprint,payload,expires])?;
        loop {
            let (count, bytes): (i64, i64) = tx.query_row(
                "SELECT count(*),coalesce(sum(length(CAST(payload AS BLOB))),0) FROM responses",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if count <= MAX_ENTRIES && bytes <= MAX_BYTES {
                break;
            }
            tx.execute("DELETE FROM responses WHERE rowid=(SELECT rowid FROM responses ORDER BY accessed LIMIT 1)",[])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_results(&self) -> Result<(), Error> {
        self.invalidate_pending();
        let _guard = self.write_gate.lock().map_err(|_| Error::StorageTask)?;
        self.connect()?.execute("DELETE FROM responses", [])?;
        Ok(())
    }

    pub fn preferences(&self) -> Result<Option<Preferences>, Error> {
        let json: Option<String> = self
            .connect()?
            .query_row("SELECT payload FROM settings WHERE id=1", [], |row| {
                row.get(0)
            })
            .optional()?;
        json.map(|s| serde_json::from_str(&s).map_err(Error::from))
            .transpose()
    }

    pub fn set_preferences(&self, value: &Preferences) -> Result<(), Error> {
        self.connect()?.execute(
            "INSERT OR REPLACE INTO settings(id,payload) VALUES(1,?)",
            [serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn offset(&self, track: &TrackKey) -> Result<i64, Error> {
        Ok(self
            .connect()?
            .query_row(
                "SELECT ms FROM offsets WHERE track=?",
                [track.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    pub fn set_offset(&self, track: &TrackKey, ms: i64) -> Result<(), Error> {
        self.connect()?.execute(
            "INSERT OR REPLACE INTO offsets(track,ms) VALUES(?,?)",
            params![track.as_str(), ms],
        )?;
        Ok(())
    }
}

pub(crate) fn track_signature(track: &Track) -> Result<String, Error> {
    Ok(serde_json::to_string(&(
        1,
        normalize(&track.title),
        normalize(&track.artist),
        track.album.as_deref().map(normalize),
        track.duration_ms,
    ))?)
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_cache_expires_and_lru_bounds_are_enforced() -> Result<(), Error> {
        let directory = tempfile::tempdir()?;
        let cache = Cache::open(directory.path())?;
        let id = ProviderId::new("lrclib")?;
        cache.store("missing", &id, "v1", None, 10)?;
        assert!(cache.lookup("missing", &id, "v1", 909)?.is_some());
        assert!(cache.lookup("missing", &id, "v1", 910)?.is_none());
        let db = cache.connect()?;
        for i in 0..MAX_ENTRIES {
            db.execute(
                "INSERT INTO responses VALUES(?, 'lrclib','v1','null',999999,?)",
                params![format!("fill-{i}"), i],
            )?;
        }
        cache.store("new", &id, "v1", None, 10)?;
        let count: i64 = db.query_row("SELECT count(*) FROM responses", [], |r| r.get(0))?;
        assert_eq!(count, MAX_ENTRIES);
        assert!(cache.lookup("new", &id, "v1", 11)?.is_some());
        assert!(cache.lookup("fill-0", &id, "v1", 11)?.is_none());
        Ok(())
    }

    #[test]
    fn a_cleared_generation_cannot_repopulate_or_delete_newer_entries() -> Result<(), Error> {
        let directory = tempfile::tempdir()?;
        let cache = Cache::open(directory.path())?;
        let id = ProviderId::new("lrclib")?;
        let old_generation = cache.generation();
        cache.clear_results()?;
        cache.store("track", &id, "new", None, 10)?;
        cache.store_generation("track", &id, "old", None, 10, old_generation)?;
        assert!(cache.lookup("track", &id, "new", 11)?.is_some());
        assert!(cache.lookup("track", &id, "old", 11)?.is_none());
        Ok(())
    }
}
