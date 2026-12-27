use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::StateError;
use crate::models::{
    BoostSession, DownloadKind, DownloadStatus, DownloadTask, InstalledPackage, SegmentState,
};

#[derive(Clone, Debug)]
pub struct StateStore {
    conn: Arc<Mutex<Connection>>,
}

impl StateStore {
    pub fn open(path: &Path) -> Result<Self, StateError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.init_schema()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StateError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.init_schema()?;
        Ok(store)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StateError> {
        self.conn
            .lock()
            .map_err(|_| StateError::Config("SQLite connection mutex poisoned".into()))
    }

    fn init_schema(&self) -> Result<(), StateError> {
        let conn = self.lock()?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS downloads (
                id TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                kind TEXT NOT NULL,
                filename TEXT NOT NULL,
                dest_path TEXT NOT NULL,
                total_size INTEGER,
                downloaded INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL,
                connections INTEGER NOT NULL DEFAULT 16,
                supports_ranges INTEGER NOT NULL DEFAULT 0,
                etag TEXT,
                sha256 TEXT,
                blake3 TEXT,
                error_message TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS download_segments (
                task_id TEXT NOT NULL,
                seg_id INTEGER NOT NULL,
                start_offset INTEGER NOT NULL,
                current_offset INTEGER NOT NULL,
                end_offset INTEGER NOT NULL,
                done INTEGER NOT NULL DEFAULT 0,
                stolen_from INTEGER,
                PRIMARY KEY (task_id, seg_id),
                FOREIGN KEY (task_id) REFERENCES downloads(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS installed_packages (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                version TEXT,
                source TEXT NOT NULL,
                provider TEXT NOT NULL,
                install_path TEXT NOT NULL,
                bin_paths_json TEXT NOT NULL,
                shortcut_path TEXT,
                sha256 TEXT,
                installed_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS boost_history (
                id TEXT PRIMARY KEY,
                target TEXT NOT NULL,
                chosen_route TEXT NOT NULL,
                direct_bps REAL NOT NULL,
                boosted_bps REAL NOT NULL,
                speedup_pct REAL NOT NULL,
                restored_initial_state INTEGER NOT NULL DEFAULT 1,
                started_at TEXT NOT NULL,
                ended_at TEXT
            );

            CREATE TABLE IF NOT EXISTS kv_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )?;
        Ok(())
    }

    pub fn upsert_download(&self, task: &DownloadTask) -> Result<(), StateError> {
        let conn = self.lock()?;
        conn.execute(
            r#"
            INSERT INTO downloads (
                id, source, kind, filename, dest_path, total_size, downloaded,
                status, connections, supports_ranges, etag, sha256, blake3,
                error_message, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            ON CONFLICT(id) DO UPDATE SET
                filename = excluded.filename,
                dest_path = excluded.dest_path,
                total_size = excluded.total_size,
                downloaded = excluded.downloaded,
                status = excluded.status,
                connections = excluded.connections,
                supports_ranges = excluded.supports_ranges,
                etag = excluded.etag,
                sha256 = excluded.sha256,
                blake3 = excluded.blake3,
                error_message = excluded.error_message,
                updated_at = excluded.updated_at
            "#,
            params![
                task.id,
                task.source,
                task.kind.as_str(),
                task.filename,
                task.dest_path.to_string_lossy().to_string(),
                task.total_size.map(|v| v as i64),
                task.downloaded as i64,
                task.status.as_str(),
                task.connections as i64,
                i32::from(task.supports_ranges),
                task.etag,
                task.sha256,
                task.blake3,
                task.error_message,
                task.created_at.to_rfc3339(),
                task.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn get_download(&self, id: &str) -> Result<Option<DownloadTask>, StateError> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                r#"
                SELECT id, source, kind, filename, dest_path, total_size, downloaded,
                       status, connections, supports_ranges, etag, sha256, blake3,
                       error_message, created_at, updated_at
                FROM downloads WHERE id = ?1
                "#,
                params![id],
                row_to_download_task,
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_downloads(&self) -> Result<Vec<DownloadTask>, StateError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT id, source, kind, filename, dest_path, total_size, downloaded,
                   status, connections, supports_ranges, etag, sha256, blake3,
                   error_message, created_at, updated_at
            FROM downloads ORDER BY created_at DESC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_download_task)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn delete_download(&self, id: &str) -> Result<bool, StateError> {
        let conn = self.lock()?;
        let changed = conn.execute("DELETE FROM downloads WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    pub fn save_segments(&self, task_id: &str, segments: &[SegmentState]) -> Result<(), StateError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM download_segments WHERE task_id = ?1",
            params![task_id],
        )?;
        {
            let mut stmt = tx.prepare(
                r#"
                INSERT INTO download_segments (
                    task_id, seg_id, start_offset, current_offset, end_offset, done, stolen_from
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
            )?;
            for seg in segments {
                stmt.execute(params![
                    task_id,
                    seg.id as i64,
                    seg.start as i64,
                    seg.current as i64,
                    seg.end as i64,
                    i32::from(seg.done),
                    seg.stolen_from.map(|v| v as i64),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_segments(&self, task_id: &str) -> Result<Vec<SegmentState>, StateError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT seg_id, start_offset, current_offset, end_offset, done, stolen_from
            FROM download_segments WHERE task_id = ?1 ORDER BY seg_id ASC
            "#,
        )?;
        let rows = stmt.query_map(params![task_id], |r| {
            Ok(SegmentState {
                id: r.get::<_, i64>(0)? as usize,
                start: r.get::<_, i64>(1)? as u64,
                current: r.get::<_, i64>(2)? as u64,
                end: r.get::<_, i64>(3)? as u64,
                done: r.get::<_, i32>(4)? != 0,
                stolen_from: r.get::<_, Option<i64>>(5)?.map(|v| v as usize),
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn upsert_package(&self, pkg: &InstalledPackage) -> Result<(), StateError> {
        let conn = self.lock()?;
        let bin_paths_json = serde_json::to_string(
            &pkg.bin_paths
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>(),
        )?;
        conn.execute(
            r#"
            INSERT INTO installed_packages (
                id, name, version, source, provider, install_path,
                bin_paths_json, shortcut_path, sha256, installed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(name) DO UPDATE SET
                version = excluded.version,
                source = excluded.source,
                provider = excluded.provider,
                install_path = excluded.install_path,
                bin_paths_json = excluded.bin_paths_json,
                shortcut_path = excluded.shortcut_path,
                sha256 = excluded.sha256,
                installed_at = excluded.installed_at
            "#,
            params![
                pkg.id,
                pkg.name,
                pkg.version,
                pkg.source,
                pkg.provider,
                pkg.install_path.to_string_lossy().to_string(),
                bin_paths_json,
                pkg.shortcut_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
                pkg.sha256,
                pkg.installed_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn get_package_by_name(&self, name: &str) -> Result<Option<InstalledPackage>, StateError> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                r#"
                SELECT id, name, version, source, provider, install_path,
                       bin_paths_json, shortcut_path, sha256, installed_at
                FROM installed_packages WHERE name = ?1
                "#,
                params![name],
                row_to_installed_package,
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_packages(&self) -> Result<Vec<InstalledPackage>, StateError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT id, name, version, source, provider, install_path,
                   bin_paths_json, shortcut_path, sha256, installed_at
            FROM installed_packages ORDER BY installed_at DESC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_installed_package)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn delete_package(&self, name: &str) -> Result<bool, StateError> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "DELETE FROM installed_packages WHERE name = ?1",
            params![name],
        )?;
        Ok(changed > 0)
    }

    pub fn record_boost_session(&self, session: &BoostSession) -> Result<(), StateError> {
        let conn = self.lock()?;
        conn.execute(
            r#"
            INSERT INTO boost_history (
                id, target, chosen_route, direct_bps, boosted_bps,
                speedup_pct, restored_initial_state, started_at, ended_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(id) DO UPDATE SET
                chosen_route = excluded.chosen_route,
                direct_bps = excluded.direct_bps,
                boosted_bps = excluded.boosted_bps,
                speedup_pct = excluded.speedup_pct,
                restored_initial_state = excluded.restored_initial_state,
                ended_at = excluded.ended_at
            "#,
            params![
                session.id,
                session.target,
                session.chosen_route,
                session.direct_bps,
                session.boosted_bps,
                session.speedup_pct,
                i32::from(session.restored_initial_state),
                session.started_at.to_rfc3339(),
                session.ended_at.map(|d| d.to_rfc3339()),
            ],
        )?;
        Ok(())
    }

    pub fn list_boost_sessions(&self, limit: usize) -> Result<Vec<BoostSession>, StateError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT id, target, chosen_route, direct_bps, boosted_bps,
                   speedup_pct, restored_initial_state, started_at, ended_at
            FROM boost_history ORDER BY started_at DESC LIMIT ?1
            "#,
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let started_raw: String = r.get(7)?;
            let ended_raw: Option<String> = r.get(8)?;
            Ok(BoostSession {
                id: r.get(0)?,
                target: r.get(1)?,
                chosen_route: r.get(2)?,
                direct_bps: r.get(3)?,
                boosted_bps: r.get(4)?,
                speedup_pct: r.get(5)?,
                restored_initial_state: r.get::<_, i32>(6)? != 0,
                started_at: parse_dt(&started_raw),
                ended_at: ended_raw.as_deref().map(parse_dt),
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }
}

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn row_to_download_task(r: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadTask> {
    let kind_s: String = r.get(2)?;
    let status_s: String = r.get(7)?;
    let dest_s: String = r.get(4)?;
    let created_s: String = r.get(14)?;
    let updated_s: String = r.get(15)?;
    Ok(DownloadTask {
        id: r.get(0)?,
        source: r.get(1)?,
        kind: DownloadKind::from_db(&kind_s),
        filename: r.get(3)?,
        dest_path: PathBuf::from(dest_s),
        total_size: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
        downloaded: r.get::<_, i64>(6)? as u64,
        status: DownloadStatus::from_db(&status_s),
        connections: r.get::<_, i64>(8)? as usize,
        supports_ranges: r.get::<_, i32>(9)? != 0,
        etag: r.get(10)?,
        sha256: r.get(11)?,
        blake3: r.get(12)?,
        error_message: r.get(13)?,
        created_at: parse_dt(&created_s),
        updated_at: parse_dt(&updated_s),
    })
}

fn row_to_installed_package(r: &rusqlite::Row<'_>) -> rusqlite::Result<InstalledPackage> {
    let install_s: String = r.get(5)?;
    let bins_json: String = r.get(6)?;
    let shortcut_s: Option<String> = r.get(7)?;
    let installed_s: String = r.get(9)?;
    let bin_paths: Vec<PathBuf> = serde_json::from_str::<Vec<String>>(&bins_json)
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    Ok(InstalledPackage {
        id: r.get(0)?,
        name: r.get(1)?,
        version: r.get(2)?,
        source: r.get(3)?,
        provider: r.get(4)?,
        install_path: PathBuf::from(install_s),
        bin_paths,
        shortcut_path: shortcut_s.map(PathBuf::from),
        sha256: r.get(8)?,
        installed_at: parse_dt(&installed_s),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn download_and_segments_crud() {
        let store = StateStore::open_in_memory().unwrap();
        let mut task = DownloadTask::new(
            "https://example.com/file.iso",
            DownloadKind::Http,
            "file.iso",
            PathBuf::from("/tmp/file.iso"),
            16,
        );
        task.total_size = Some(1024);
        task.supports_ranges = true;
        store.upsert_download(&task).unwrap();

        let segs = vec![
            SegmentState {
                id: 0,
                start: 0,
                current: 256,
                end: 512,
                done: false,
                stolen_from: None,
            },
            SegmentState {
                id: 1,
                start: 512,
                current: 1024,
                end: 1024,
                done: true,
                stolen_from: Some(0),
            },
        ];
        store.save_segments(&task.id, &segs).unwrap();

        let loaded = store.get_download(&task.id).unwrap().unwrap();
        assert_eq!(loaded.filename, "file.iso");
        assert_eq!(loaded.total_size, Some(1024));

        let loaded_segs = store.load_segments(&task.id).unwrap();
        assert_eq!(loaded_segs, segs);

        assert!(store.delete_download(&task.id).unwrap());
        assert!(store.get_download(&task.id).unwrap().is_none());
    }

    #[test]
    fn package_and_boost_history_crud() {
        let store = StateStore::open_in_memory().unwrap();
        let pkg = InstalledPackage {
            id: Uuid::new_v4().to_string(),
            name: "ripgrep".into(),
            version: Some("14.1.1".into()),
            source: "BurntSushi/ripgrep".into(),
            provider: "github".into(),
            install_path: PathBuf::from("/tmp/apps/ripgrep"),
            bin_paths: vec![PathBuf::from("/tmp/bin/rg")],
            shortcut_path: None,
            sha256: Some("abc".into()),
            installed_at: Utc::now(),
        };
        store.upsert_package(&pkg).unwrap();
        assert_eq!(store.list_packages().unwrap().len(), 1);
        assert_eq!(
            store.get_package_by_name("ripgrep").unwrap().unwrap().version,
            Some("14.1.1".into())
        );
        assert!(store.delete_package("ripgrep").unwrap());
        assert!(store.list_packages().unwrap().is_empty());

        let boost = BoostSession {
            id: Uuid::new_v4().to_string(),
            target: "steam".into(),
            chosen_route: "warp".into(),
            direct_bps: 1_000_000.0,
            boosted_bps: 3_500_000.0,
            speedup_pct: 250.0,
            restored_initial_state: true,
            started_at: Utc::now(),
            ended_at: Some(Utc::now()),
        };
        store.record_boost_session(&boost).unwrap();
        assert_eq!(store.list_boost_sessions(10).unwrap().len(), 1);
    }
}
