-- FolderNote SQLite schema (Section 7 of Product & Technical Design Document)
-- Migration 1: baseline schema shipped with FolderNote 1.0. Every statement is
-- idempotent so it can be applied to an existing 1.0 database without data loss.

CREATE TABLE IF NOT EXISTS folder (
  id INTEGER PRIMARY KEY,
  uid TEXT UNIQUE NOT NULL,        -- stable UUID, never changes
  path TEXT NOT NULL,
  volume_uuid TEXT NOT NULL,       -- persistent volume UUID or GUID, never st_dev
  file_id TEXT,                    -- inode (macOS) or File ID (Windows)
  bookmark BLOB,                   -- macOS security-scoped bookmark
  last_seen_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_folder_path ON folder(path);
CREATE INDEX IF NOT EXISTS idx_folder_vol_file ON folder(volume_uuid, file_id);

CREATE TABLE IF NOT EXISTS note (
  folder_uid TEXT PRIMARY KEY REFERENCES folder(uid) ON DELETE CASCADE,
  title TEXT NOT NULL,
  summary TEXT NOT NULL,
  body_md TEXT NOT NULL,
  status TEXT,
  color TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  private INTEGER NOT NULL DEFAULT 0,
  review_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS draft ( -- autosave target, one row per folder
  folder_uid TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  summary TEXT NOT NULL,
  body_md TEXT NOT NULL,
  saved_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tag (
  id INTEGER PRIMARY KEY,
  name TEXT UNIQUE NOT NULL,
  color TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS note_tag (
  folder_uid TEXT NOT NULL REFERENCES folder(uid) ON DELETE CASCADE,
  tag_id INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
  PRIMARY KEY (folder_uid, tag_id)
);

CREATE TABLE IF NOT EXISTS note_version (
  id INTEGER PRIMARY KEY,
  folder_uid TEXT NOT NULL REFERENCES folder(uid) ON DELETE CASCADE,
  body_md TEXT NOT NULL,
  saved_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS stats_cache (
  folder_uid TEXT PRIMARY KEY REFERENCES folder(uid) ON DELETE CASCADE,
  items INTEGER NOT NULL,
  bytes INTEGER NOT NULL,
  newest_mtime INTEGER NOT NULL,
  top_types TEXT NOT NULL,
  computed_at INTEGER NOT NULL
);

-- Standalone FTS5 index synced manually inside the note write transaction.
-- Private notes (private = 1) and drafts are NEVER inserted here.
CREATE VIRTUAL TABLE IF NOT EXISTS note_fts USING fts5(
  folder_uid UNINDEXED,
  title,
  summary,
  body_md
);
