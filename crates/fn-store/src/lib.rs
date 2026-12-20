//! SQLite storage engine with versioned, additive-only migrations, WAL mode,
//! cached prepared statements, FTS5 search with ranking/highlighting/pagination/
//! cancellation, incremental version diffs, integrity verification, backups and
//! exports.
//!
//! Compatibility contract: databases created by FolderNote 1.0 are opened in
//! place. Migrations only add tables/columns/indexes; no user data is ever
//! dropped or reset. Private notes keep being excluded from FTS, snapshots,
//! sidecars and plaintext exports.

pub mod biometric;

use fn_core::{
    DraftRecord, FolderRecord, NoteRecord, NoteVersion, StatsCache, content_hash,
    may_export_plaintext, may_index_note, parse_search_query,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use similar::TextDiff;
use std::path::Path;
use std::time::{Duration, Instant};
use thiserror::Error;
use uuid::Uuid;

const SCHEMA_V1: &str = include_str!("schema.sql");

/// Additive migration 2: content fingerprints, incremental diffs, index state.
const MIGRATION_V2: &str = r"
CREATE TABLE IF NOT EXISTS note_version_diff (
  version_id INTEGER PRIMARY KEY REFERENCES note_version(id) ON DELETE CASCADE,
  base_version_id INTEGER,
  patch TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS index_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_note_updated ON note(updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_note_version_folder ON note_version(folder_uid, saved_at DESC);
";

const MIGRATIONS: &[(u32, &str, &str)] = &[
    (1, "baseline schema", SCHEMA_V1),
    (
        2,
        "content hash, word count, incremental version diffs, index state",
        MIGRATION_V2,
    ),
];

/// Additive ALTER TABLE statements for migration 2 (kept separate because
/// SQLite has no `ADD COLUMN IF NOT EXISTS`).
const V2_COLUMNS: &[(&str, &str)] = &[
    ("note", "content_hash TEXT NOT NULL DEFAULT ''"),
    ("note", "word_count INTEGER NOT NULL DEFAULT 0"),
];

/// Hard cap on rows returned per search page.
pub const MAX_SEARCH_LIMIT: usize = 500;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported export format: {0}")]
    UnsupportedFormat(String),
    #[error("migration {version} failed: {reason}")]
    Migration { version: u32, reason: String },
    #[error("operation cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportEntry {
    pub folder_uid: String,
    pub path: String,
    pub title: String,
    pub summary: String,
    pub body_md: String,
    pub status: Option<String>,
    pub color: Option<String>,
    pub pinned: bool,
    pub private: bool,
    pub tags: Vec<String>,
    pub updated_at: i64,
}

/// One ranked, highlighted search hit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub folder_uid: String,
    pub path: String,
    pub title: String,
    pub summary: String,
    pub snippet: String,
    pub score: f64,
    pub status: Option<String>,
    pub color: Option<String>,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub updated_at: i64,
}

/// Paginated search response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    pub total: usize,
    pub offset: usize,
    pub has_more: bool,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrityReport {
    pub ok: bool,
    pub messages: Vec<String>,
    pub fts_missing: usize,
    pub fts_orphaned: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub content_hash: String,
    pub folders: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationInfo {
    pub version: u32,
    pub description: String,
    pub applied_at: i64,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens (or creates) the database, applies additive migrations and tunes
    /// the connection for a desktop workload.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        // WAL is persistent per database and safe to set on every open.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "cache_size", -8000i64)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let mut conn = Connection::open_in_memory()?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Read-only access to the underlying connection (used for PRAGMA checks
    /// and integration tests).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn schema_version(&self) -> Result<u32, StoreError> {
        let v: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migration",
            [],
            |r| r.get(0),
        )?;
        Ok(v as u32)
    }

    pub fn migration_history(&self) -> Result<Vec<MigrationInfo>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT version, description, applied_at FROM schema_migration ORDER BY version",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(MigrationInfo {
                version: r.get(0)?,
                description: r.get(1)?,
                applied_at: r.get(2)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Upsert a folder record and return its stable `folder.uid`.
    pub fn upsert_folder(
        &self,
        path: &str,
        volume_uuid: &str,
        file_id: Option<&str>,
        now_unix: i64,
    ) -> Result<String, StoreError> {
        if let Some(fid) = file_id {
            let existing: Option<String> = self
                .conn
                .prepare_cached("SELECT uid FROM folder WHERE volume_uuid = ?1 AND file_id = ?2")?
                .query_row(params![volume_uuid, fid], |r| r.get(0))
                .optional()?;
            if let Some(uid) = existing {
                self.conn
                    .prepare_cached(
                        "UPDATE folder SET path = ?1, last_seen_at = ?2 WHERE uid = ?3",
                    )?
                    .execute(params![path, now_unix, uid])?;
                return Ok(uid);
            }
        }

        let existing: Option<String> = self
            .conn
            .prepare_cached("SELECT uid FROM folder WHERE path = ?1")?
            .query_row(params![path], |r| r.get(0))
            .optional()?;
        if let Some(uid) = existing {
            self.conn
                .prepare_cached(
                    "UPDATE folder SET volume_uuid = ?1, file_id = COALESCE(?2, file_id), last_seen_at = ?3 WHERE uid = ?4",
                )?
                .execute(params![volume_uuid, file_id, now_unix, uid])?;
            return Ok(uid);
        }

        let uid = Uuid::new_v4().to_string();
        self.conn
            .prepare_cached(
                "INSERT INTO folder (uid, path, volume_uuid, file_id, last_seen_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![uid, path, volume_uuid, file_id, now_unix])?;
        Ok(uid)
    }

    /// Saves a note, records a version snapshot + incremental diff (unless
    /// private), clears the draft, updates tags and syncs `note_fts` **inside
    /// one transaction**.
    pub fn save_note(&mut self, note: &NoteRecord, tags: &[String]) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        let hash = content_hash(&note.body_md);
        let word_count = note.body_md.split_whitespace().count() as i64;

        // Previous body for incremental diff (only used for non-private notes).
        let previous: Option<(i64, String)> = if note.private {
            None
        } else {
            tx.prepare_cached(
                "SELECT id, body_md FROM note_version WHERE folder_uid = ?1 ORDER BY saved_at DESC, id DESC LIMIT 1",
            )?
            .query_row(params![note.folder_uid], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
        };

        tx.prepare_cached(
            "INSERT INTO note (folder_uid, title, summary, body_md, status, color, pinned, private, review_at, created_at, updated_at, content_hash, word_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(folder_uid) DO UPDATE SET
               title = excluded.title,
               summary = excluded.summary,
               body_md = excluded.body_md,
               status = excluded.status,
               color = excluded.color,
               pinned = excluded.pinned,
               private = excluded.private,
               review_at = excluded.review_at,
               updated_at = excluded.updated_at,
               content_hash = excluded.content_hash,
               word_count = excluded.word_count",
        )?
        .execute(params![
            note.folder_uid,
            note.title,
            note.summary,
            note.body_md,
            note.status,
            note.color,
            i64::from(note.pinned),
            i64::from(note.private),
            note.review_at,
            note.created_at,
            note.updated_at,
            hash,
            word_count,
        ])?;

        // Tags
        tx.prepare_cached("DELETE FROM note_tag WHERE folder_uid = ?1")?
            .execute(params![note.folder_uid])?;
        for name in tags {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                continue;
            }
            tx.prepare_cached("INSERT OR IGNORE INTO tag (name, color) VALUES (?1, '#6366F1')")?
                .execute(params![trimmed])?;
            let tag_id: i64 = tx
                .prepare_cached("SELECT id FROM tag WHERE name = ?1")?
                .query_row(params![trimmed], |r| r.get(0))?;
            tx.prepare_cached(
                "INSERT OR IGNORE INTO note_tag (folder_uid, tag_id) VALUES (?1, ?2)",
            )?
            .execute(params![note.folder_uid, tag_id])?;
        }

        // Clear autosave draft on explicit save
        tx.prepare_cached("DELETE FROM draft WHERE folder_uid = ?1")?
            .execute(params![note.folder_uid])?;

        // Snapshot + incremental diff. Private notes never keep plaintext
        // snapshots, and locking a note private purges older ones.
        if !note.private {
            let identical = previous
                .as_ref()
                .is_some_and(|(_, body)| body == &note.body_md);
            if !identical {
                tx.prepare_cached(
                    "INSERT INTO note_version (folder_uid, body_md, saved_at) VALUES (?1, ?2, ?3)",
                )?
                .execute(params![
                    note.folder_uid,
                    note.body_md,
                    note.updated_at
                ])?;
                let version_id = tx.last_insert_rowid();
                let (base_id, patch) = match &previous {
                    Some((base_id, old_body)) => {
                        (Some(*base_id), Self::diff_versions(old_body, &note.body_md))
                    }
                    None => (None, String::new()),
                };
                tx.prepare_cached(
                    "INSERT OR REPLACE INTO note_version_diff (version_id, base_version_id, patch, created_at) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![version_id, base_id, patch, note.updated_at])?;
                // Keep history bounded: retain the newest 200 snapshots per folder.
                tx.prepare_cached(
                    "DELETE FROM note_version WHERE folder_uid = ?1 AND id NOT IN (
                        SELECT id FROM note_version WHERE folder_uid = ?1 ORDER BY saved_at DESC, id DESC LIMIT 200
                    )",
                )?
                .execute(params![note.folder_uid])?;
            }
        } else {
            tx.prepare_cached("DELETE FROM note_version WHERE folder_uid = ?1")?
                .execute(params![note.folder_uid])?;
        }

        // Manual transactional FTS5 sync — single privacy gate.
        tx.prepare_cached("DELETE FROM note_fts WHERE folder_uid = ?1")?
            .execute(params![note.folder_uid])?;
        if may_index_note(note) {
            tx.prepare_cached(
                "INSERT INTO note_fts (folder_uid, title, summary, body_md) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![note.folder_uid, note.title, note.summary, note.body_md])?;
        }

        tx.commit()?;
        Ok(())
    }

    pub fn save_draft(&self, draft: &DraftRecord) -> Result<(), StoreError> {
        self.conn
            .prepare_cached(
                "INSERT INTO draft (folder_uid, title, summary, body_md, saved_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(folder_uid) DO UPDATE SET
                   title = excluded.title,
                   summary = excluded.summary,
                   body_md = excluded.body_md,
                   saved_at = excluded.saved_at",
            )?
            .execute(params![
                draft.folder_uid,
                draft.title,
                draft.summary,
                draft.body_md,
                draft.saved_at,
            ])?;
        Ok(())
    }

    pub fn get_draft(&self, folder_uid: &str) -> Result<Option<DraftRecord>, StoreError> {
        self.conn
            .prepare_cached(
                "SELECT folder_uid, title, summary, body_md, saved_at FROM draft WHERE folder_uid = ?1",
            )?
            .query_row(params![folder_uid], |r| {
                Ok(DraftRecord {
                    folder_uid: r.get(0)?,
                    title: r.get(1)?,
                    summary: r.get(2)?,
                    body_md: r.get(3)?,
                    saved_at: r.get(4)?,
                })
            })
            .optional()
            .map_err(Into::into)
    }

    /// Rebuilds the entire `note_fts` table from `note` (drift-repair job).
    pub fn rebuild_fts_index(&mut self) -> Result<usize, StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM note_fts", [])?;
        let inserted = tx.execute(
            "INSERT INTO note_fts (folder_uid, title, summary, body_md)
             SELECT folder_uid, title, summary, body_md FROM note WHERE private = 0",
            [],
        )?;
        tx.commit()?;
        Ok(inserted)
    }

    /// Counts rows that are in `note` (non-private) but missing from FTS and
    /// rows that are in FTS but should not be.
    pub fn fts_drift(&self) -> Result<(usize, usize), StoreError> {
        let missing: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM note n WHERE n.private = 0
               AND NOT EXISTS (SELECT 1 FROM note_fts f WHERE f.folder_uid = n.folder_uid)",
            [],
            |r| r.get(0),
        )?;
        let orphaned: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM note_fts f WHERE NOT EXISTS (
                 SELECT 1 FROM note n WHERE n.folder_uid = f.folder_uid AND n.private = 0)",
            [],
            |r| r.get(0),
        )?;
        Ok((missing as usize, orphaned as usize))
    }

    /// Full integrity verification: SQLite `integrity_check`, foreign keys and
    /// FTS drift. Optionally repairs FTS drift in place.
    pub fn verify_and_repair(&mut self, repair: bool) -> Result<IntegrityReport, StoreError> {
        let mut messages = Vec::new();
        let mut ok = true;
        {
            let mut stmt = self.conn.prepare("PRAGMA integrity_check")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for row in rows {
                let msg = row?;
                if msg != "ok" {
                    ok = false;
                    messages.push(msg);
                }
            }
        }
        {
            let mut stmt = self.conn.prepare("PRAGMA foreign_key_check")?;
            let count = stmt.query_map([], |_| Ok(()))?.count();
            if count > 0 {
                ok = false;
                messages.push(format!("{count} foreign key violation(s)"));
            }
        }
        let (mut missing, mut orphaned) = self.fts_drift()?;
        if (missing > 0 || orphaned > 0) && repair {
            self.rebuild_fts_index()?;
            missing = 0;
            orphaned = 0;
            messages.push("FTS5 index rebuilt".to_string());
        } else if missing > 0 || orphaned > 0 {
            ok = false;
            messages.push(format!(
                "FTS5 drift: {missing} missing, {orphaned} orphaned row(s)"
            ));
        }
        Ok(IntegrityReport {
            ok,
            messages,
            fts_missing: missing,
            fts_orphaned: orphaned,
        })
    }

    /// Returns `(total_notes, private_notes)` for dashboard counters.
    pub fn count_notes(&self) -> Result<(usize, usize), StoreError> {
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM note", [], |r| r.get(0))?;
        let private: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM note WHERE private = 1", [], |r| {
                    r.get(0)
                })?;
        Ok((total as usize, private as usize))
    }

    /// Returns `(YYYY-MM-DD local date, notes updated that day)` for the last `days` days.
    pub fn activity_by_day(&self, days: i64) -> Result<Vec<(String, usize)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT date(updated_at, 'unixepoch', 'localtime') AS d, COUNT(*)
             FROM note
             WHERE updated_at >= strftime('%s','now') - ?1 * 86400
             GROUP BY d ORDER BY d ASC",
        )?;
        let rows = stmt.query_map(params![days], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_noted_paths(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT f.path FROM folder f INNER JOIN note n ON n.folder_uid = f.uid",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_note_by_path(
        &self,
        path: &str,
        include_private_unlocked: bool,
    ) -> Result<Option<(NoteRecord, Vec<String>, Option<StatsCache>)>, StoreError> {
        let note_opt = self
            .conn
            .prepare_cached(
                "SELECT n.folder_uid, n.title, n.summary, n.body_md, n.status, n.color,
                        n.pinned, n.private, n.review_at, n.created_at, n.updated_at
                 FROM note n
                 INNER JOIN folder f ON f.uid = n.folder_uid
                 WHERE f.path = ?1",
            )?
            .query_row(params![path], |r| {
                Ok(NoteRecord {
                    folder_uid: r.get(0)?,
                    title: r.get(1)?,
                    summary: r.get(2)?,
                    body_md: r.get(3)?,
                    status: r.get(4)?,
                    color: r.get(5)?,
                    pinned: r.get::<_, i64>(6)? != 0,
                    private: r.get::<_, i64>(7)? != 0,
                    review_at: r.get(8)?,
                    created_at: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            })
            .optional()?;

        let Some(note) = note_opt else {
            return Ok(None);
        };
        if note.private && !include_private_unlocked {
            return Ok(None);
        }

        let tags = self.get_tags(&note.folder_uid)?;
        let stats = self.get_stats(&note.folder_uid)?;
        Ok(Some((note, tags, stats)))
    }

    pub fn get_tags(&self, folder_uid: &str) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.name FROM tag t
             INNER JOIN note_tag nt ON nt.tag_id = t.id
             WHERE nt.folder_uid = ?1
             ORDER BY t.name ASC",
        )?;
        let rows = stmt.query_map(params![folder_uid], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_stats(&self, folder_uid: &str) -> Result<Option<StatsCache>, StoreError> {
        self.conn
            .prepare_cached(
                "SELECT folder_uid, items, bytes, newest_mtime, top_types, computed_at
                 FROM stats_cache WHERE folder_uid = ?1",
            )?
            .query_row(params![folder_uid], |r| {
                Ok(StatsCache {
                    folder_uid: r.get(0)?,
                    items: r.get::<_, i64>(1)? as u64,
                    bytes: r.get::<_, i64>(2)? as u64,
                    newest_mtime: r.get(3)?,
                    top_types: r.get(4)?,
                    computed_at: r.get(5)?,
                })
            })
            .optional()
            .map_err(Into::into)
    }

    pub fn put_stats(&self, stats: &StatsCache) -> Result<(), StoreError> {
        self.conn
            .prepare_cached(
                "INSERT INTO stats_cache (folder_uid, items, bytes, newest_mtime, top_types, computed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(folder_uid) DO UPDATE SET
                   items = excluded.items,
                   bytes = excluded.bytes,
                   newest_mtime = excluded.newest_mtime,
                   top_types = excluded.top_types,
                   computed_at = excluded.computed_at",
            )?
            .execute(params![
                stats.folder_uid,
                stats.items as i64,
                stats.bytes as i64,
                stats.newest_mtime,
                stats.top_types,
                stats.computed_at,
            ])?;
        Ok(())
    }

    /// One-shot search (first page, no cancellation). Kept for API compatibility.
    pub fn search(&self, raw_query: &str, limit: usize) -> Result<Vec<ExportEntry>, StoreError> {
        let page = self.search_page(raw_query, limit, 0, None)?;
        Ok(page
            .hits
            .into_iter()
            .map(|h| ExportEntry {
                folder_uid: h.folder_uid,
                path: h.path,
                title: h.title,
                summary: h.summary,
                body_md: String::new(),
                status: h.status,
                color: h.color,
                pinned: h.pinned,
                private: false,
                tags: h.tags,
                updated_at: h.updated_at,
            })
            .collect())
    }

    /// Ranked, highlighted, paginated, cancellable search.
    ///
    /// `cancel` is polled between rows; when it returns `true` the search stops
    /// and returns [`StoreError::Cancelled`] without touching the database.
    pub fn search_page(
        &self,
        raw_query: &str,
        limit: usize,
        offset: usize,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<SearchPage, StoreError> {
        let started = Instant::now();
        let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
        let q = parse_search_query(raw_query);
        let fts_query = if q.text.trim().is_empty() {
            None
        } else {
            Some(build_fts_query(&q.text))
        };

        // Build WHERE clauses + bound parameters dynamically so filters are
        // applied inside SQLite (and therefore before LIMIT/OFFSET).
        let mut where_parts: Vec<String> = vec!["n.private = 0".to_string()];
        let mut binds: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(fts) = &fts_query {
            where_parts.push("note_fts MATCH ?".to_string());
            binds.push(fts.clone().into());
        }
        if let Some(status) = &q.status {
            where_parts.push("lower(COALESCE(n.status, '')) = ?".to_string());
            binds.push(status.to_lowercase().into());
        }
        if let Some(path_sub) = &q.path_contains {
            where_parts.push("lower(f.path) LIKE ? ESCAPE '\\'".to_string());
            let esc = path_sub
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            binds.push(format!("%{esc}%").into());
        }
        if let Some(before) = &q.before_date {
            where_parts.push("n.updated_at < strftime('%s', ?)".to_string());
            binds.push(before.clone().into());
        }
        for tag in &q.tags {
            where_parts.push(
                "EXISTS (SELECT 1 FROM note_tag nt INNER JOIN tag t ON t.id = nt.tag_id
                         WHERE nt.folder_uid = n.folder_uid AND lower(t.name) = ?)"
                    .to_string(),
            );
            binds.push(tag.to_lowercase().into());
        }
        let where_sql = where_parts.join(" AND ");

        let from_sql = if fts_query.is_some() {
            "FROM note_fts
             INNER JOIN note n ON n.folder_uid = note_fts.folder_uid
             INNER JOIN folder f ON f.uid = n.folder_uid"
        } else {
            "FROM note n INNER JOIN folder f ON f.uid = n.folder_uid"
        };

        // Total count (same filters).
        let count_sql = format!("SELECT COUNT(*) {from_sql} WHERE {where_sql}");
        if canceled(cancel) {
            return Err(StoreError::Cancelled);
        }
        let total: i64 = self
            .conn
            .prepare(&count_sql)?
            .query_row(rusqlite::params_from_iter(binds.iter()), |r| r.get(0))?;

        let (select_sql, order_sql) = if fts_query.is_some() {
            (
                "SELECT f.uid, f.path, n.title, n.summary,
                        snippet(note_fts, 3, '<mark>', '</mark>', '…', 14),
                        bm25(note_fts, 0.0, 8.0, 4.0, 1.0),
                        n.status, n.color, n.pinned, n.updated_at",
                "ORDER BY bm25(note_fts, 0.0, 8.0, 4.0, 1.0) ASC, n.pinned DESC, n.updated_at DESC",
            )
        } else {
            (
                "SELECT f.uid, f.path, n.title, n.summary, n.summary, 0.0,
                        n.status, n.color, n.pinned, n.updated_at",
                "ORDER BY n.pinned DESC, n.updated_at DESC",
            )
        };
        let query_sql =
            format!("{select_sql} {from_sql} WHERE {where_sql} {order_sql} LIMIT ? OFFSET ?");

        let mut page_binds = binds.clone();
        page_binds.push((limit as i64).into());
        page_binds.push((offset as i64).into());

        let mut stmt = self.conn.prepare(&query_sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(page_binds.iter()))?;
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            if canceled(cancel) {
                return Err(StoreError::Cancelled);
            }
            let folder_uid: String = row.get(0)?;
            let tags = self.get_tags(&folder_uid)?;
            hits.push(SearchHit {
                folder_uid,
                path: row.get(1)?,
                title: row.get(2)?,
                summary: row.get(3)?,
                snippet: row.get(4)?,
                score: row.get(5)?,
                status: row.get(6)?,
                color: row.get(7)?,
                pinned: row.get::<_, i64>(8)? != 0,
                updated_at: row.get(9)?,
                tags,
            });
        }
        let fetched = hits.len();
        Ok(SearchPage {
            hits,
            total: total as usize,
            offset,
            has_more: offset + fetched < total as usize,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }

    pub fn delete_note_by_path(&mut self, path: &str) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let uid: Option<String> = tx
            .prepare_cached("SELECT uid FROM folder WHERE path = ?1")?
            .query_row(params![path], |r| r.get(0))
            .optional()?;
        let Some(uid) = uid else {
            return Ok(false);
        };
        tx.prepare_cached("DELETE FROM note_fts WHERE folder_uid = ?1")?
            .execute(params![uid])?;
        tx.prepare_cached("DELETE FROM draft WHERE folder_uid = ?1")?
            .execute(params![uid])?;
        let deleted = tx
            .prepare_cached("DELETE FROM note WHERE folder_uid = ?1")?
            .execute(params![uid])?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    pub fn relink_folder(
        &self,
        folder_uid: &str,
        new_path: &str,
        new_volume_uuid: &str,
        now_unix: i64,
    ) -> Result<(), StoreError> {
        self.conn
            .prepare_cached(
                "UPDATE folder SET path = ?1, volume_uuid = ?2, last_seen_at = ?3 WHERE uid = ?4",
            )?
            .execute(params![new_path, new_volume_uuid, now_unix, folder_uid])?;
        Ok(())
    }

    pub fn list_folders(&self) -> Result<Vec<FolderRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, uid, path, volume_uuid, file_id, bookmark, last_seen_at FROM folder",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(FolderRecord {
                id: Some(r.get(0)?),
                uid: r.get(1)?,
                path: r.get(2)?,
                volume_uuid: r.get(3)?,
                file_id: r.get(4)?,
                bookmark: r.get(5)?,
                last_seen_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Newest-first version history (capped at 200 snapshots per folder on save).
    pub fn get_versions(&self, folder_uid: &str) -> Result<Vec<NoteVersion>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, folder_uid, body_md, saved_at FROM note_version
             WHERE folder_uid = ?1 ORDER BY saved_at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![folder_uid], |r| {
            Ok(NoteVersion {
                id: r.get(0)?,
                folder_uid: r.get(1)?,
                body_md: r.get(2)?,
                saved_at: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Returns the stored incremental patch for a version, if any.
    pub fn get_version_patch(&self, version_id: i64) -> Result<Option<String>, StoreError> {
        self.conn
            .prepare_cached("SELECT patch FROM note_version_diff WHERE version_id = ?1")?
            .query_row(params![version_id], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    /// Restores a previous version's body as the current note body (records a
    /// new snapshot; never deletes history).
    pub fn restore_version(
        &mut self,
        folder_uid: &str,
        version_id: i64,
        now_unix: i64,
    ) -> Result<bool, StoreError> {
        let body: Option<String> = self
            .conn
            .prepare_cached("SELECT body_md FROM note_version WHERE id = ?1 AND folder_uid = ?2")?
            .query_row(params![version_id, folder_uid], |r| r.get(0))
            .optional()?;
        let Some(body) = body else { return Ok(false) };
        let tags = self.get_tags(folder_uid)?;
        let Some((note, _, _)) = self.get_note_by_path_by_uid(folder_uid)? else {
            return Ok(false);
        };
        let mut updated = note;
        updated.body_md = body;
        updated.updated_at = now_unix;
        self.save_note(&updated, &tags)?;
        Ok(true)
    }

    fn get_note_by_path_by_uid(
        &self,
        folder_uid: &str,
    ) -> Result<Option<(NoteRecord, Vec<String>, Option<StatsCache>)>, StoreError> {
        let note = self
            .conn
            .prepare_cached(
                "SELECT folder_uid, title, summary, body_md, status, color, pinned, private,
                        review_at, created_at, updated_at FROM note WHERE folder_uid = ?1",
            )?
            .query_row(params![folder_uid], |r| {
                Ok(NoteRecord {
                    folder_uid: r.get(0)?,
                    title: r.get(1)?,
                    summary: r.get(2)?,
                    body_md: r.get(3)?,
                    status: r.get(4)?,
                    color: r.get(5)?,
                    pinned: r.get::<_, i64>(6)? != 0,
                    private: r.get::<_, i64>(7)? != 0,
                    review_at: r.get(8)?,
                    created_at: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            })
            .optional()?;
        Ok(note.map(|n| (n, Vec::new(), None)))
    }

    /// Groups non-private notes with identical content fingerprints.
    pub fn find_duplicates(&self) -> Result<Vec<DuplicateGroup>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT n.content_hash, f.uid, f.path
             FROM note n INNER JOIN folder f ON f.uid = n.folder_uid
             WHERE n.private = 0 AND n.content_hash <> ''
               AND n.content_hash IN (
                 SELECT content_hash FROM note WHERE private = 0 AND content_hash <> ''
                 GROUP BY content_hash HAVING COUNT(*) > 1
               )
             ORDER BY n.content_hash, f.path",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut groups: Vec<DuplicateGroup> = Vec::new();
        for row in rows {
            let (hash, uid, path) = row?;
            match groups.last_mut() {
                Some(g) if g.content_hash == hash => g.folders.push((uid, path)),
                _ => groups.push(DuplicateGroup {
                    content_hash: hash,
                    folders: vec![(uid, path)],
                }),
            }
        }
        Ok(groups)
    }

    /// Runs lightweight periodic maintenance (`PRAGMA optimize` + WAL checkpoint).
    pub fn run_maintenance(&self) -> Result<(), StoreError> {
        self.conn
            .execute_batch("PRAGMA optimize; PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    pub fn diff_versions(old_body: &str, new_body: &str) -> String {
        TextDiff::from_lines(old_body, new_body)
            .unified_diff()
            .header("previous", "current")
            .to_string()
    }

    pub fn export_all(
        &self,
        format: &str,
        include_private_unlocked: bool,
    ) -> Result<String, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.uid, f.path, n.title, n.summary, n.body_md, n.status, n.color, n.pinned, n.private, n.updated_at
             FROM note n INNER JOIN folder f ON f.uid = n.folder_uid
             ORDER BY n.pinned DESC, f.path ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ExportEntry {
                folder_uid: r.get(0)?,
                path: r.get(1)?,
                title: r.get(2)?,
                summary: r.get(3)?,
                body_md: r.get(4)?,
                status: r.get(5)?,
                color: r.get(6)?,
                pinned: r.get::<_, i64>(7)? != 0,
                private: r.get::<_, i64>(8)? != 0,
                tags: Vec::new(),
                updated_at: r.get(9)?,
            })
        })?;

        let mut entries = Vec::new();
        for row in rows {
            let mut e = row?;
            let probe = NoteRecord {
                folder_uid: e.folder_uid.clone(),
                title: e.title.clone(),
                summary: e.summary.clone(),
                body_md: e.body_md.clone(),
                status: e.status.clone(),
                color: e.color.clone(),
                pinned: e.pinned,
                private: e.private,
                review_at: None,
                created_at: 0,
                updated_at: e.updated_at,
            };
            if !may_export_plaintext(&probe, include_private_unlocked) {
                continue;
            }
            e.tags = self.get_tags(&e.folder_uid)?;
            entries.push(e);
        }

        match format.to_lowercase().as_str() {
            "json" => Ok(serde_json::to_string_pretty(&entries)?),
            "csv" => {
                let mut out = String::from("path,title,summary,status,tags,pinned\n");
                for e in entries {
                    out.push_str(&format!(
                        "\"{}\",\"{}\",\"{}\",\"{}\",\"{}\",{}\n",
                        e.path.replace('"', "\"\""),
                        e.title.replace('"', "\"\""),
                        e.summary.replace('"', "\"\""),
                        e.status.unwrap_or_default().replace('"', "\"\""),
                        e.tags.join(";"),
                        e.pinned
                    ));
                }
                Ok(out)
            }
            "md" | "markdown" => {
                let mut out = String::from("# FolderNote Export\n\n");
                for e in entries {
                    out.push_str(&format!(
                        "## {}\n- **Path:** `{}`\n- **Summary:** {}\n\n{}\n\n",
                        e.title, e.path, e.summary, e.body_md
                    ));
                }
                Ok(out)
            }
            "html" => {
                use std::fmt::Write as _;
                let mut out = String::from(
                    "<!doctype html><html><head><meta charset='utf-8'><title>FolderNote Export</title></head><body><h1>FolderNote Index</h1>",
                );
                for e in entries {
                    // Every user-controlled field is escaped; note bodies are
                    // rendered through the safe Markdown pipeline (raw HTML is
                    // escaped and dangerous URI schemes are stripped).
                    let body_html = fn_core::markdown::render_markdown_safe(&e.body_md);
                    let _ = write!(
                        out,
                        "<article><h2>{}</h2><p><strong>{}</strong></p><p><code>{}</code></p><div class=\"note-body\">{}</div></article>",
                        html_escape(&e.title),
                        html_escape(&e.summary),
                        html_escape(&e.path),
                        body_html
                    );
                }
                out.push_str("</body></html>");
                Ok(out)
            }
            other => Err(StoreError::UnsupportedFormat(other.to_string())),
        }
    }

    /// Consistent online backup via `VACUUM INTO`, written atomically.
    pub fn backup_to(&self, dest_path: &Path) -> Result<(), StoreError> {
        let dir = dest_path.parent().filter(|p| !p.as_os_str().is_empty());
        if let Some(dir) = dir {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = tempfile::Builder::new()
            .prefix(".foldernote-backup-")
            .suffix(".db.tmp")
            .tempfile_in(dir.unwrap_or_else(|| Path::new(".")))?;
        let tmp_path = tmp.path().to_path_buf();
        // Close the temp file handle before SQLite writes to the path.
        drop(tmp);
        let _ = std::fs::remove_file(&tmp_path);
        self.conn.execute(
            "VACUUM INTO ?1",
            params![tmp_path.to_string_lossy().as_ref()],
        )?;
        std::fs::rename(&tmp_path, dest_path)?;
        Ok(())
    }

    /// Replaces the current database contents from a backup file, keeping the
    /// existing database intact if the backup fails to open or is corrupt.
    pub fn restore_from_backup(&mut self, backup_path: &Path) -> Result<(), StoreError> {
        let src =
            Connection::open_with_flags(backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let check: String = src.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(StoreError::Migration {
                version: 0,
                reason: format!("backup failed integrity check: {check}"),
            });
        }
        // rusqlite's online backup API copies page-by-page into the live DB.
        let backup = rusqlite::backup::Backup::new(&src, &mut self.conn)?;
        backup.run_to_completion(64, Duration::from_millis(5), None)?;
        drop(backup);
        drop(src);
        migrate(&mut self.conn)?;
        Ok(())
    }
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn canceled(cancel: Option<&dyn Fn() -> bool>) -> bool {
    cancel.is_some_and(|c| c())
}

/// Turns user text into a safe FTS5 MATCH expression: every term is quoted and
/// the final term is a prefix query. FTS operators typed by the user are
/// treated as literal text, so malformed queries never error out.
pub fn build_fts_query(text: &str) -> String {
    let terms: Vec<String> = text
        .split_whitespace()
        .map(|t| t.replace('"', ""))
        .filter(|t| !t.is_empty())
        .take(16)
        .collect();
    let mut out = String::new();
    for (i, term) in terms.iter().enumerate() {
        if i > 0 {
            out.push_str(" AND ");
        }
        out.push('"');
        out.push_str(term);
        out.push('"');
        if i + 1 == terms.len() {
            out.push('*');
        }
    }
    out
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        params![table],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v == 1)
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Applies every pending migration exactly once inside a transaction.
///
/// A FolderNote 1.0 database has the baseline tables but no
/// `schema_migration` table. It is detected, stamped as version 1 without
/// touching the data, then upgraded additively to the latest version.
fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migration (
           version INTEGER PRIMARY KEY,
           description TEXT NOT NULL,
           applied_at INTEGER NOT NULL
         );",
    )?;

    // Legacy 1.0 database detection.
    let has_history: i64 =
        conn.query_row("SELECT COUNT(*) FROM schema_migration", [], |r| r.get(0))?;
    if has_history == 0 && table_exists(conn, "folder")? {
        conn.execute(
            "INSERT INTO schema_migration (version, description, applied_at) VALUES (1, ?1, ?2)",
            params![
                "baseline schema (detected existing 1.0 database)",
                now_unix()
            ],
        )?;
    }

    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migration",
        [],
        |r| r.get(0),
    )?;

    for (version, description, sql) in MIGRATIONS {
        if i64::from(*version) <= current {
            continue;
        }
        let tx = conn.transaction()?;
        // Migration 1 only runs on brand-new databases (legacy stamped above).
        tx.execute_batch(sql).map_err(|e| StoreError::Migration {
            version: *version,
            reason: e.to_string(),
        })?;
        if *version == 2 {
            for (table, column_def) in V2_COLUMNS {
                let column = column_def.split_whitespace().next().unwrap_or_default();
                if !column_exists(&tx, table, column)? {
                    tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column_def};"))
                        .map_err(|e| StoreError::Migration {
                            version: *version,
                            reason: e.to_string(),
                        })?;
                }
            }
            // Backfill fingerprints for notes written by FolderNote 1.0.
            let mut stmt =
                tx.prepare("SELECT folder_uid, body_md FROM note WHERE content_hash = ''")?;
            let rows: Vec<(String, String)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            for (uid, body) in rows {
                tx.execute(
                    "UPDATE note SET content_hash = ?1, word_count = ?2 WHERE folder_uid = ?3",
                    params![
                        content_hash(&body),
                        body.split_whitespace().count() as i64,
                        uid
                    ],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO schema_migration (version, description, applied_at) VALUES (?1, ?2, ?3)",
            params![version, description, now_unix()],
        )?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(uid: &str, title: &str, body: &str, private: bool) -> NoteRecord {
        NoteRecord {
            folder_uid: uid.into(),
            title: title.into(),
            summary: format!("{title} summary"),
            body_md: body.into(),
            status: Some("Active".into()),
            color: None,
            pinned: false,
            private,
            review_at: None,
            created_at: 1,
            updated_at: 2,
        }
    }

    #[test]
    fn fts_excludes_private_notes_and_clears_drafts() {
        let mut store = Store::open_in_memory().unwrap();
        let uid = store
            .upsert_folder("/tmp/secret", "vol-1", Some("123"), 1)
            .unwrap();

        let draft = DraftRecord {
            folder_uid: uid.clone(),
            title: "Temp".into(),
            summary: "WIP".into(),
            body_md: "unsaved".into(),
            saved_at: 2,
        };
        store.save_draft(&draft).unwrap();
        assert!(store.get_draft(&uid).unwrap().is_some());

        let mut n = note(&uid, "Tax Docs", "Sensitive receipts", false);
        store.save_note(&n, &["finance".into()]).unwrap();
        assert!(store.get_draft(&uid).unwrap().is_none());
        assert_eq!(store.search("filings", 10).unwrap().len(), 0);
        assert_eq!(store.search("receipts", 10).unwrap().len(), 1);

        // Lock it private: FTS row and plaintext version snapshots must disappear.
        n.private = true;
        n.updated_at = 4;
        store.save_note(&n, &["finance".into()]).unwrap();
        assert_eq!(store.search("receipts", 10).unwrap().len(), 0);
        assert!(store.get_versions(&uid).unwrap().is_empty());
        assert_eq!(store.export_all("json", false).unwrap(), "[]");
        let (missing, orphaned) = store.fts_drift().unwrap();
        assert_eq!((missing, orphaned), (0, 0));
    }

    #[test]
    fn search_ranks_highlights_and_paginates() {
        let mut store = Store::open_in_memory().unwrap();
        let mut ids = Vec::new();
        for i in 0..5 {
            let uid = store
                .upsert_folder(&format!("/tmp/alpha-{i}"), "vol", None, 1)
                .unwrap();
            let mut n = note(
                &uid,
                &format!("Alpha {i}"),
                &format!("deployment runbook {i}"),
                false,
            );
            n.updated_at = 100 + i;
            store.save_note(&n, &["ops".into()]).unwrap();
            ids.push(uid);
        }
        let page = store
            .search_page("deployment tag:ops status:active path:alpha", 2, 0, None)
            .unwrap();
        assert_eq!(page.hits.len(), 2);
        assert_eq!(page.total, 5);
        assert!(page.has_more);
        assert!(page.hits[0].snippet.contains("<mark>deployment</mark>"));
        let page2 = store
            .search_page("deployment tag:ops status:active path:alpha", 2, 2, None)
            .unwrap();
        assert_eq!(page2.hits.len(), 2);
        assert_ne!(page.hits[0].folder_uid, page2.hits[0].folder_uid);
    }

    #[test]
    fn search_can_be_cancelled() {
        let mut store = Store::open_in_memory().unwrap();
        for i in 0..3 {
            let uid = store
                .upsert_folder(&format!("/tmp/c{i}"), "vol", None, 1)
                .unwrap();
            store
                .save_note(&note(&uid, "Cancel", "token", false), &[])
                .unwrap();
        }
        let err = store
            .search_page("token", 10, 0, Some(&|| true))
            .unwrap_err();
        assert!(matches!(err, StoreError::Cancelled));
        // Malformed FTS syntax is treated as literal text, not an error.
        assert!(store.search("AND OR NOT \" (", 10).is_ok());
    }

    #[test]
    fn incremental_version_diffs_are_stored() {
        let mut store = Store::open_in_memory().unwrap();
        let uid = store.upsert_folder("/tmp/v", "vol", None, 1).unwrap();
        let mut n = note(&uid, "V", "line one\nline two\n", false);
        store.save_note(&n, &[]).unwrap();
        n.body_md = "line one\nline TWO changed\n".into();
        n.updated_at = 3;
        store.save_note(&n, &[]).unwrap();
        let versions = store.get_versions(&uid).unwrap();
        assert_eq!(versions.len(), 2);
        let patch = store.get_version_patch(versions[0].id).unwrap().unwrap();
        assert!(patch.contains("-line two"));
        assert!(patch.contains("+line TWO changed"));
        // Unchanged body does not create a duplicate snapshot.
        store.save_note(&n, &[]).unwrap();
        assert_eq!(store.get_versions(&uid).unwrap().len(), 2);
        // Restore older version.
        let old_id = versions[1].id;
        assert!(store.restore_version(&uid, old_id, 10).unwrap());
        assert_eq!(store.get_versions(&uid).unwrap().len(), 3);
    }

    #[test]
    fn duplicate_detection_groups_identical_bodies() {
        let mut store = Store::open_in_memory().unwrap();
        let a = store.upsert_folder("/tmp/d1", "vol", None, 1).unwrap();
        let b = store.upsert_folder("/tmp/d2", "vol", None, 1).unwrap();
        let c = store.upsert_folder("/tmp/d3", "vol", None, 1).unwrap();
        store
            .save_note(&note(&a, "A", "same body", false), &[])
            .unwrap();
        store
            .save_note(&note(&b, "B", "same body", false), &[])
            .unwrap();
        store
            .save_note(&note(&c, "C", "different", false), &[])
            .unwrap();
        let dups = store.find_duplicates().unwrap();
        assert_eq!(dups.len(), 1);
        assert_eq!(dups[0].folders.len(), 2);
    }

    #[test]
    fn integrity_check_and_repair_rebuilds_fts() {
        let mut store = Store::open_in_memory().unwrap();
        let uid = store.upsert_folder("/tmp/i", "vol", None, 1).unwrap();
        store
            .save_note(&note(&uid, "Integrity", "findme", false), &[])
            .unwrap();
        // Simulate drift.
        store.conn.execute("DELETE FROM note_fts", []).unwrap();
        let report = store.verify_and_repair(false).unwrap();
        assert!(!report.ok);
        assert_eq!(report.fts_missing, 1);
        let report = store.verify_and_repair(true).unwrap();
        assert!(report.ok);
        assert_eq!(store.search("findme", 10).unwrap().len(), 1);
    }

    #[test]
    fn backup_and_restore_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("main.db");
        let backup = dir.path().join("backup.db");
        let mut store = Store::open(&db).unwrap();
        let uid = store.upsert_folder("/tmp/b", "vol", None, 1).unwrap();
        store
            .save_note(&note(&uid, "Backup", "persisted", false), &[])
            .unwrap();
        store.backup_to(&backup).unwrap();
        assert!(backup.exists());
        // Wipe and restore from backup.
        store.delete_note_by_path("/tmp/b").unwrap();
        assert_eq!(store.search("persisted", 10).unwrap().len(), 0);
        store.restore_from_backup(&backup).unwrap();
        assert!(store.get_note_by_path("/tmp/b", false).unwrap().is_some());
    }

    #[test]
    fn legacy_1_0_database_migrates_in_place_without_data_loss() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&db).unwrap();
            // Exact FolderNote 1.0 baseline schema (no schema_migration, no v2 columns).
            conn.execute_batch(include_str!("../tests/fixtures/legacy_v1.sql"))
                .unwrap();
            conn.execute_batch(
                "INSERT INTO folder (uid, path, volume_uuid, file_id, last_seen_at)
                   VALUES ('legacy-uid', '/Users/demo/Client', 'vol-legacy', '42', 1700000000);
                 INSERT INTO note (folder_uid, title, summary, body_md, status, color, pinned, private, review_at, created_at, updated_at)
                   VALUES ('legacy-uid', 'Legacy client', 'Kept from 1.0', 'legacy searchable token', 'Active', '#d95f1e', 1, 0, NULL, 1700000000, 1700000001);
                 INSERT INTO tag (id, name, color) VALUES (1, 'client', '#d95f1e');
                 INSERT INTO note_tag (folder_uid, tag_id) VALUES ('legacy-uid', 1);
                 INSERT INTO note_version (folder_uid, body_md, saved_at) VALUES ('legacy-uid', 'legacy searchable token', 1700000001);
                 INSERT INTO note_fts (folder_uid, title, summary, body_md)
                   VALUES ('legacy-uid', 'Legacy client', 'Kept from 1.0', 'legacy searchable token');",
            )
            .unwrap();
        }
        let mut store = Store::open(&db).unwrap();
        assert_eq!(store.schema_version().unwrap(), 2);
        let history = store.migration_history().unwrap();
        assert_eq!(history.len(), 2);
        assert!(
            history[0]
                .description
                .contains("detected existing 1.0 database")
        );
        // Existing row, tag and FTS index survive the in-place upgrade.
        let hit = store
            .get_note_by_path("/Users/demo/Client", false)
            .unwrap()
            .unwrap();
        assert_eq!(hit.0.title, "Legacy client");
        assert_eq!(hit.1, vec!["client"]);
        assert_eq!(store.search("legacy searchable", 10).unwrap().len(), 1);
        // v2 columns were backfilled for the legacy note.
        let (hash, words): (String, i64) = store
            .connection()
            .query_row(
                "SELECT content_hash, word_count FROM note WHERE folder_uid = 'legacy-uid'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(hash, content_hash("legacy searchable token"));
        assert_eq!(words, 3);
        // Re-opening is idempotent: no duplicate migrations or data resets.
        drop(store);
        let store = Store::open(&db).unwrap();
        assert_eq!(store.migration_history().unwrap().len(), 2);
        assert_eq!(store.search("legacy searchable", 10).unwrap().len(), 1);
    }

    #[test]
    fn html_export_escapes_untrusted_markdown() {
        let mut store = Store::open_in_memory().unwrap();
        let uid = store.upsert_folder("/tmp/x", "vol", None, 1).unwrap();
        let mut n = note(
            &uid,
            "<img src=x onerror=alert(1)>",
            "<script>alert(1)</script>\n\n[bad](javascript:alert(1))",
            false,
        );
        n.private = false;
        store.save_note(&n, &[]).unwrap();
        let html = store.export_all("html", false).unwrap();
        assert!(!html.contains("<script>"));
        assert!(!html.contains("href=\"javascript:"));
        assert!(!html.contains("<img src=x"));
    }
}
