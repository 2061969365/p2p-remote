use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use p2p_proto::{DeviceInfo, NetworkConfig, ProtoError, ReleaseArtifact};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use thiserror::Error;

use crate::auth::MasterToken;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol validation error: {0}")]
    Proto(#[from] ProtoError),
    #[error("database lock poisoned")]
    LockPoisoned,
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if path.as_os_str() == ":memory:" {
            return Self::open_in_memory();
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    std::io::Error::new(
                        err.kind(),
                        format!(
                            "failed to create database directory '{}': {err}",
                            parent.display()
                        ),
                    )
                })?;
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        let conn = Connection::open_with_flags(path, flags).map_err(|err| {
            std::io::Error::other(format!(
                "failed to open sqlite database '{}': {err}",
                path.display()
            ))
        })?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.configure_and_init()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.configure_and_init()?;
        Ok(store)
    }

    fn configure_and_init(&self) -> Result<(), StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS devices (
                device_id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                last_seen_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS network_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                json TEXT NOT NULL,
                updated_at_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS releases (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                platform TEXT NOT NULL,
                arch TEXT NOT NULL,
                version TEXT NOT NULL,
                filename TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                sha256 TEXT NOT NULL,
                download_url TEXT NOT NULL,
                UNIQUE(platform, arch, version, filename)
            );
            "#,
        )?;
        Ok(())
    }

    /// Loads or initializes the master token.
    ///
    /// If `override_token` is supplied and non-empty, it is stored and returned as-is.
    /// Otherwise, if no token exists in `meta`, a random 32-char hex token is generated
    /// and persisted. Returns `(token, was_generated)`.
    pub fn load_or_create_master_token(
        &self,
        override_token: Option<&str>,
    ) -> Result<(String, bool), StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        if let Some(tok) = override_token.map(str::trim).filter(|s| !s.is_empty()) {
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('master_token', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![tok],
            )?;
            return Ok((tok.to_string(), false));
        }

        let existing: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'master_token'",
                [],
                |row| row.get(0),
            )
            .optional()?;

        if let Some(tok) = existing {
            return Ok((tok, false));
        }

        let generated = MasterToken::generate_random();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('master_token', ?1)",
            params![&generated],
        )?;
        Ok((generated, true))
    }

    pub fn get_network_config(&self) -> Result<NetworkConfig, StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let json: Option<String> = conn
            .query_row("SELECT json FROM network_config WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?;

        match json {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(NetworkConfig::default()),
        }
    }

    pub fn set_network_config(&self, config: &NetworkConfig) -> Result<(), StoreError> {
        config.validate()?;
        let json = serde_json::to_string(config)?;
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO network_config (id, json, updated_at_unix) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET json = excluded.json, updated_at_unix = excluded.updated_at_unix",
            params![json, config.updated_at_unix as i64],
        )?;
        Ok(())
    }

    pub fn upsert_device(&self, device: &DeviceInfo) -> Result<(), StoreError> {
        let json = serde_json::to_string(device)?;
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO devices (device_id, json, last_seen_unix) VALUES (?1, ?2, ?3)
             ON CONFLICT(device_id) DO UPDATE SET json = excluded.json, last_seen_unix = excluded.last_seen_unix",
            params![device.device_id, json, device.last_seen_unix as i64],
        )?;
        Ok(())
    }

    pub fn set_device_online(&self, device_id: &str, online: bool) -> Result<(), StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT json FROM devices WHERE device_id = ?1",
                params![device_id],
                |row| row.get(0),
            )
            .optional()?;

        if let Some(json) = raw {
            let mut device: DeviceInfo = serde_json::from_str(&json)?;
            device.online = online;
            let updated = serde_json::to_string(&device)?;
            conn.execute(
                "UPDATE devices SET json = ?1 WHERE device_id = ?2",
                params![updated, device_id],
            )?;
        }
        Ok(())
    }

    pub fn list_devices(&self) -> Result<Vec<DeviceInfo>, StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let mut stmt = conn.prepare("SELECT json FROM devices ORDER BY device_id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut devices = Vec::new();
        for row in rows {
            devices.push(serde_json::from_str(&row?)?);
        }
        Ok(devices)
    }

    pub fn delete_device(&self, device_id: &str) -> Result<bool, StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let changed = conn.execute(
            "DELETE FROM devices WHERE device_id = ?1",
            params![device_id],
        )?;
        Ok(changed > 0)
    }

    pub fn list_releases(&self) -> Result<Vec<ReleaseArtifact>, StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT platform, arch, version, filename, size_bytes, sha256, download_url
             FROM releases ORDER BY version DESC, platform ASC, arch ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ReleaseArtifact {
                platform: row.get(0)?,
                arch: row.get(1)?,
                version: row.get(2)?,
                filename: row.get(3)?,
                size_bytes: row.get::<_, i64>(4)? as u64,
                sha256: row.get(5)?,
                download_url: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn upsert_release(&self, artifact: &ReleaseArtifact) -> Result<(), StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO releases (platform, arch, version, filename, size_bytes, sha256, download_url)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(platform, arch, version, filename) DO UPDATE SET
               size_bytes = excluded.size_bytes,
               sha256 = excluded.sha256,
               download_url = excluded.download_url",
            params![
                artifact.platform,
                artifact.arch,
                artifact.version,
                artifact.filename,
                artifact.size_bytes as i64,
                artifact.sha256,
                artifact.download_url,
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn open_in_memory_and_colon_memory_work() {
        let s1 = Store::open_in_memory().expect("open_in_memory");
        let (tok1, generated1) = s1.load_or_create_master_token(None).expect("token");
        assert!(generated1);
        assert!(!tok1.is_empty());

        let s2 = Store::open(":memory:").expect("open(:memory:)");
        let (tok2, generated2) = s2
            .load_or_create_master_token(Some("fixed-tok"))
            .expect("token");
        assert!(!generated2);
        assert_eq!(tok2, "fixed-tok");
    }

    #[test]
    fn open_file_creates_parent_and_persists_data() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("p2p_store_test_{}_{nanos}", std::process::id()));
        let db_path = dir.join("nested").join("controller.db");

        {
            let store = Store::open(&db_path).expect("open file store");
            let (tok, generated) = store
                .load_or_create_master_token(None)
                .expect("create token");
            assert!(generated);
            assert!(!tok.is_empty());
        }

        {
            let reopened = Store::open(&db_path).expect("reopen file store");
            let (tok, generated) = reopened
                .load_or_create_master_token(None)
                .expect("reload token");
            assert!(!generated);
            assert!(!tok.is_empty());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
