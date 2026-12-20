//! SQLite storage engine with manual transactional FTS5 sync, drafts, version
//! history + unified diffs, orphan tracking, privacy gates, backups, and exports.

pub mod biometric;

use fn_core::{
    may_export_plaintext, may_index_note, parse_search_query, DraftRecord, FolderRecord,
    NoteRecord, NoteVersion, StatsCache,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use similar::TextDiff;
use std::path::Path;
use thiserror::Error;
use uuid::Uuid;

const SCHEMA_SQL: &str = include_str!("schema.sql");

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

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self { conn })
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
            if let Some(uid) = self
                .conn
                .query_row(
                    "SELECT uid FROM folder WHERE volume_uuid = ?1 AND file_id = ?2",
                    params![volume_uuid, fid],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                self.conn.execute(
                    "UPDATE folder SET path = ?1, last_seen_at = ?2 WHERE uid = ?3",
                    params![path, now_unix, uid],
                )?;
                return Ok(uid);
            }
        }

        if let Some(uid) = self
            .conn
            .query_row(
                "SELECT uid FROM folder WHERE path = ?1",
                params![path],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            self.conn.execute(
                "UPDATE folder SET volume_uuid = ?1, file_id = COALESCE(?2, file_id), last_seen_at = ?3 WHERE uid = ?4",
                params![volume_uuid, file_id, now_unix, uid],
            )?;
            return Ok(uid);
        }

        let uid = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO folder (uid, path, volume_uuid, file_id, last_seen_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![uid, path, volume_uuid, file_id, now_unix],
        )?;
        Ok(uid)
    }

    /// Saves a note, records a version snapshot (unless private), clears draft,
    /// updates tags, and syncs `note_fts` **inside one transaction**.
    pub fn save_note(
        &mut self,
        note: &NoteRecord,
        tags: &[String],
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;

        tx.execute(
            "INSERT INTO note (folder_uid, title, summary, body_md, status, color, pinned, private, review_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(folder_uid) DO UPDATE SET
               title = excluded.title,
               summary = excluded.summary,
               body_md = excluded.body_md,
               status = excluded.status,
               color = excluded.color,
               pinned = excluded.pinned,
               private = excluded.private,
               review_at = excluded.review_at,
               updated_at = excluded.updated_at",
            params![
                note.folder_uid,
                note.title,
                note.summary,
                note.body_md,
                note.status,
                note.color,
                if note.pinned { 1 } else { 0 },
                if note.private { 1 } else { 0 },
                note.review_at,
                note.created_at,
                note.updated_at,
            ],
        )?;

        // Tags
        tx.execute(
            "DELETE FROM note_tag WHERE folder_uid = ?1",
            params![note.folder_uid],
        )?;
        for name in tags {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO tag (name, color) VALUES (?1, '#6366F1')",
                params![trimmed],
            )?;
            let tag_id: i64 = tx.query_row(
                "SELECT id FROM tag WHERE name = ?1",
                params![trimmed],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO note_tag (folder_uid, tag_id) VALUES (?1, ?2)",
                params![note.folder_uid, tag_id],
            )?;
        }

        // Clear autosave draft on explicit save
        tx.execute(
            "DELETE FROM draft WHERE folder_uid = ?1",
            params![note.folder_uid],
        )?;

        // Record snapshot in note_version (skip plaintext snapshots when marked private)
        if !note.private {
            tx.execute(
                "INSERT INTO note_version (folder_uid, body_md, saved_at) VALUES (?1, ?2, ?3)",
                params![note.folder_uid, note.body_md, note.updated_at],
            )?;
        } else {
            // Ensure no older plaintext snapshots remain after locking a note private
            tx.execute(
                "DELETE FROM note_version WHERE folder_uid = ?1",
                params![note.folder_uid],
            )?;
        }

        // Manual transactional FTS5 sync — single privacy gate.
        tx.execute(
            "DELETE FROM note_fts WHERE folder_uid = ?1",
            params![note.folder_uid],
        )?;
        if may_index_note(note) {
            tx.execute(
                "INSERT INTO note_fts (folder_uid, title, summary, body_md) VALUES (?1, ?2, ?3, ?4)",
                params![note.folder_uid, note.title, note.summary, note.body_md],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    pub fn save_draft(&self, draft: &DraftRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO draft (folder_uid, title, summary, body_md, saved_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(folder_uid) DO UPDATE SET
               title = excluded.title,
               summary = excluded.summary,
               body_md = excluded.body_md,
               saved_at = excluded.saved_at",
            params![
                draft.folder_uid,
                draft.title,
                draft.summary,
                draft.body_md,
                draft.saved_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_draft(&self, folder_uid: &str) -> Result<Option<DraftRecord>, StoreError> {
        self.conn
            .query_row(
                "SELECT folder_uid, title, summary, body_md, saved_at FROM draft WHERE folder_uid = ?1",
                params![folder_uid],
                |r| {
                    Ok(DraftRecord {
                        folder_uid: r.get(0)?,
                        title: r.get(1)?,
                        summary: r.get(2)?,
                        body_md: r.get(3)?,
                        saved_at: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Rebuilds the entire `note_fts` table from `note` (nightly drift-repair job).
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

    /// Returns `(total_notes, private_notes)` for dashboard counters.
    pub fn count_notes(&self) -> Result<(usize, usize), StoreError> {
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM note", [], |r| r.get(0))?;
        let private: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM note WHERE private = 1", [], |r| r.get(0))?;
        Ok((total as usize, private as usize))
    }

    /// Returns `(YYYY-MM-DD local date, notes updated that day)` for the last `days` days.
    pub fn activity_by_day(&self, days: i64) -> Result<Vec<(String, usize)>, StoreError> {
        let mut stmt = self.conn.prepare(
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
        let mut stmt = self.conn.prepare(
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
            .query_row(
                "SELECT n.folder_uid, n.title, n.summary, n.body_md, n.status, n.color,
                        n.pinned, n.private, n.review_at, n.created_at, n.updated_at
                 FROM note n
                 INNER JOIN folder f ON f.uid = n.folder_uid
                 WHERE f.path = ?1",
                params![path],
                |r| {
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
                },
            )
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
        let mut stmt = self.conn.prepare(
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
            .query_row(
                "SELECT folder_uid, items, bytes, newest_mtime, top_types, computed_at
                 FROM stats_cache WHERE folder_uid = ?1",
                params![folder_uid],
                |r| {
                    Ok(StatsCache {
                        folder_uid: r.get(0)?,
                        items: r.get::<_, i64>(1)? as u64,
                        bytes: r.get::<_, i64>(2)? as u64,
                        newest_mtime: r.get(3)?,
                        top_types: r.get(4)?,
                        computed_at: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn put_stats(&self, stats: &StatsCache) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO stats_cache (folder_uid, items, bytes, newest_mtime, top_types, computed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(folder_uid) DO UPDATE SET
               items = excluded.items,
               bytes = excluded.bytes,
               newest_mtime = excluded.newest_mtime,
               top_types = excluded.top_types,
               computed_at = excluded.computed_at",
            params![
                stats.folder_uid,
                stats.items as i64,
                stats.bytes as i64,
                stats.newest_mtime,
                stats.top_types,
                stats.computed_at,
            ],
        )?;
        Ok(())
    }

    pub fn search(&self, raw_query: &str, limit: usize) -> Result<Vec<ExportEntry>, StoreError> {
        let q = parse_search_query(raw_query);
        let mut results = Vec::new();

        let sql = if q.text.is_empty() {
            "SELECT f.uid, f.path, n.title, n.summary, n.body_md, n.status, n.color, n.pinned, n.private, n.updated_at
             FROM note n INNER JOIN folder f ON f.uid = n.folder_uid
             WHERE n.private = 0
             ORDER BY n.pinned DESC, n.updated_at DESC
             LIMIT ?1"
        } else {
            "SELECT f.uid, f.path, n.title, n.summary, n.body_md, n.status, n.color, n.pinned, n.private, n.updated_at
             FROM note_fts fts
             INNER JOIN note n ON n.folder_uid = fts.folder_uid
             INNER JOIN folder f ON f.uid = n.folder_uid
             WHERE n.private = 0 AND note_fts MATCH ?2
             ORDER BY n.pinned DESC, n.updated_at DESC
             LIMIT ?1"
        };

        let mut stmt = self.conn.prepare(sql)?;
        let mapper = |r: &rusqlite::Row<'_>| {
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
        };

        let rows = if q.text.is_empty() {
            stmt.query_map(params![limit as i64], mapper)?
        } else {
            let fts_match = format!("\"{}\"*", q.text.replace('"', ""));
            stmt.query_map(params![limit as i64, fts_match], mapper)?
        };

        for row in rows {
            let mut entry = row?;
            entry.tags = self.get_tags(&entry.folder_uid)?;
            if let Some(ref st) = q.status {
                if entry.status.as_deref().map(|s| s.to_lowercase()).as_deref() != Some(st.as_str())
                {
                    continue;
                }
            }
            if let Some(ref p) = q.path_contains {
                if !entry.path.to_lowercase().contains(&p.to_lowercase()) {
                    continue;
                }
            }
            if !q.tags.is_empty() {
                let lower: Vec<String> = entry.tags.iter().map(|t| t.to_lowercase()).collect();
                if !q.tags.iter().all(|req| lower.contains(req)) {
                    continue;
                }
            }
            results.push(entry);
        }

        Ok(results)
    }

    pub fn delete_note_by_path(&mut self, path: &str) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let uid: Option<String> = tx
            .query_row("SELECT uid FROM folder WHERE path = ?1", params![path], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(uid) = uid else {
            return Ok(false);
        };
        tx.execute("DELETE FROM note_fts WHERE folder_uid = ?1", params![uid])?;
        tx.execute("DELETE FROM draft WHERE folder_uid = ?1", params![uid])?;
        let deleted = tx.execute("DELETE FROM note WHERE folder_uid = ?1", params![uid])?;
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
        self.conn.execute(
            "UPDATE folder SET path = ?1, volume_uuid = ?2, last_seen_at = ?3 WHERE uid = ?4",
            params![new_path, new_volume_uuid, now_unix, folder_uid],
        )?;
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

    pub fn get_versions(&self, folder_uid: &str) -> Result<Vec<NoteVersion>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, folder_uid, body_md, saved_at FROM note_version
             WHERE folder_uid = ?1 ORDER BY saved_at DESC",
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
                let mut out = String::from(
                    "<!doctype html><html><head><meta charset='utf-8'><title>FolderNote Export</title></head><body><h1>FolderNote Index</h1><ul>",
                );
                for e in entries {
                    out.push_str(&format!(
                        "<li><strong>{}</strong> — {} (<code>{}</code>)</li>",
                        e.title, e.summary, e.path
                    ));
                }
                out.push_str("</ul></body></html>");
                Ok(out)
            }
            other => Err(StoreError::UnsupportedFormat(other.to_string())),
        }
    }

    pub fn backup_to(&self, dest_path: &Path) -> Result<(), StoreError> {
        self.conn.execute(
            "VACUUM INTO ?1",
            params![dest_path.to_string_lossy().as_ref()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_excludes_private_notes_and_clears_drafts() {
        let mut store = Store::open_in_memory().unwrap();
        let uid = store.upsert_folder("/tmp/secret", "vol-1", Some("123"), 1).unwrap();

        let draft = DraftRecord {
            folder_uid: uid.clone(),
            title: "Temp".into(),
            summary: "WIP".into(),
            body_md: "unsaved".into(),
            saved_at: 2,
        };
        store.save_draft(&draft).unwrap();
        assert!(store.get_draft(&uid).unwrap().is_some());

        let mut note = NoteRecord {
            folder_uid: uid.clone(),
            title: "Tax Docs".into(),
            summary: "2026 filings".into(),
            body_md: "Sensitive receipts".into(),
            status: Some("Active".into()),
            color: None,
            pinned: false,
            private: false,
            review_at: None,
            created_at: 3,
            updated_at: 3,
        };
        store.save_note(&note, &["finance".into()]).unwrap();
        assert!(store.get_draft(&uid).unwrap().is_none());
        assert_eq!(store.search("filings", 10).unwrap().len(), 1);

        // Lock it private: FTS row and plaintext version snapshots must disappear.
        note.private = true;
        note.updated_at = 4;
        store.save_note(&note, &["finance".into()]).unwrap();
        assert_eq!(store.search("filings", 10).unwrap().len(), 0);
        assert!(store.get_versions(&uid).unwrap().is_empty());
        assert_eq!(store.export_all("json", false).unwrap(), "[]");
    }
}
