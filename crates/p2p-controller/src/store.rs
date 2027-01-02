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
        let _ = conn.pragma_update(None, "journal_size_limit", 16_777_216i64);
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

    /// Truncates the SQLite WAL file and runs the SQLite query planner optimizer.
    pub fn checkpoint_wal(&self) -> Result<(), StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA optimize;")?;
        Ok(())
    }

    async fn run_blocking<F, T>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        let store = self.clone();
        tokio::task::spawn_blocking(move || f(store))
            .await
            .map_err(|err| {
                StoreError::Io(std::io::Error::other(format!(
                    "sqlite blocking task failed: {err}"
                )))
            })?
    }

    pub async fn checkpoint_wal_async(&self) -> Result<(), StoreError> {
        self.run_blocking(|s| s.checkpoint_wal()).await
    }

    pub async fn get_network_config_async(&self) -> Result<NetworkConfig, StoreError> {
        self.run_blocking(|s| s.get_network_config()).await
    }

    pub async fn set_network_config_async(&self, config: NetworkConfig) -> Result<(), StoreError> {
        self.run_blocking(move |s| s.set_network_config(&config))
            .await
    }

    pub async fn upsert_device_async(&self, device: DeviceInfo) -> Result<(), StoreError> {
        self.run_blocking(move |s| s.upsert_device(&device)).await
    }

    pub async fn set_device_online_async(
        &self,
        device_id: String,
        online: bool,
    ) -> Result<(), StoreError> {
        self.run_blocking(move |s| s.set_device_online(&device_id, online))
            .await
    }

    pub async fn list_devices_async(&self) -> Result<Vec<DeviceInfo>, StoreError> {
        self.run_blocking(|s| s.list_devices()).await
    }

    pub async fn get_device_async(&self, device_id: String) -> Result<Option<DeviceInfo>, StoreError> {
        self.run_blocking(move |s| s.get_device(&device_id)).await
    }

    pub async fn delete_device_async(&self, device_id: String) -> Result<bool, StoreError> {
        self.run_blocking(move |s| s.delete_device(&device_id))
            .await
    }

    pub async fn list_releases_async(&self) -> Result<Vec<ReleaseArtifact>, StoreError> {
        self.run_blocking(|s| s.list_releases()).await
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
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let existing: Option<DeviceInfo> = conn
            .query_row(
                "SELECT json FROM devices WHERE device_id = ?1",
                params![device.device_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .and_then(|raw| serde_json::from_str::<DeviceInfo>(&raw).ok());

        let mut merged = device.clone();
        if let Some(prev) = existing {
            let incoming_inconclusive = is_inconclusive_nat(&merged.nat_type);
            let prev_conclusive = !is_inconclusive_nat(&prev.nat_type);
            if incoming_inconclusive && prev_conclusive {
                let prev_wan = primary_public_ipv4(&prev.ipv4_candidates);
                let new_wan = primary_public_ipv4(&merged.ipv4_candidates);
                if new_wan.is_none() || new_wan == prev_wan {
                    merged.nat_type = prev.nat_type;
                    merged.port_step = prev.port_step;
                }
            }
        }

        let json = serde_json::to_string(&merged)?;
        conn.execute(
            "INSERT INTO devices (device_id, json, last_seen_unix) VALUES (?1, ?2, ?3)
             ON CONFLICT(device_id) DO UPDATE SET json = excluded.json, last_seen_unix = excluded.last_seen_unix",
            params![merged.device_id, json, merged.last_seen_unix as i64],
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

    pub fn get_device(&self, device_id: &str) -> Result<Option<DeviceInfo>, StoreError> {
        let conn = self.conn.lock().map_err(|_| StoreError::LockPoisoned)?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT json FROM devices WHERE device_id = ?1",
                params![device_id],
                |row| row.get(0),
            )
            .optional()?;
        match raw {
            Some(json) => Ok(Some(serde_json::from_str(&json)?)),
            None => Ok(None),
        }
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

fn is_inconclusive_nat(label: &str) -> bool {
    let trimmed = label.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unclassified")
}

fn primary_public_ipv4(candidates: &[String]) -> Option<std::net::Ipv4Addr> {
    candidates.iter().find_map(|s| {
        let addr = s.parse::<std::net::SocketAddr>().ok()?;
        match addr.ip() {
            std::net::IpAddr::V4(v4) if !v4.is_private() && !v4.is_loopback() => Some(v4),
            _ => None,
        }
    })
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

    #[test]
    fn unclassified_heartbeat_preserves_known_nat_type() {
        let store = Store::open_in_memory().expect("open_in_memory");
        let base = DeviceInfo {
            device_id: "onecloud-armv7".to_string(),
            name: "OneCloud".to_string(),
            os: p2p_proto::DeviceOs::Linux,
            arch: "armv7".to_string(),
            version: "0.1.0".to_string(),
            online: true,
            last_seen_unix: 100,
            ipv4_candidates: vec!["203.0.113.20:4000".to_string()],
            ipv6_candidates: Vec::new(),
            nat_type: "RandomSymmetric".to_string(),
            port_step: 3,
            virtual_ip: None,
            capabilities: p2p_proto::DeviceCapabilities::default(),
        };
        store.upsert_device(&base).expect("insert known nat");

        // Same WAN IP with transient STUN unclassified must NOT wipe RandomSymmetric.
        let mut transient = base.clone();
        transient.nat_type = "unclassified".to_string();
        transient.port_step = 1;
        transient.last_seen_unix = 200;
        transient.ipv4_candidates = vec!["203.0.113.20:4099".to_string()];
        store
            .upsert_device(&transient)
            .expect("upsert transient unclassified");
        let after = store
            .list_devices()
            .expect("list")
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(after.nat_type, "RandomSymmetric");
        assert_eq!(after.port_step, 3);
        assert_eq!(after.ipv4_candidates, vec!["203.0.113.20:4099".to_string()]);
    }

    #[tokio::test]
    async fn journal_size_limit_and_wal_checkpoint_work() {
        let store = Store::open_in_memory().expect("open_in_memory");
        {
            let conn = store.conn.lock().unwrap();
            let limit: i64 = conn
                .query_row("PRAGMA journal_size_limit", [], |row| row.get(0))
                .expect("read journal_size_limit");
            assert_eq!(limit, 16_777_216);
        }
        store.checkpoint_wal().expect("sync checkpoint_wal");
        store
            .checkpoint_wal_async()
            .await
            .expect("async checkpoint_wal");
    }
}
