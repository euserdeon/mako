//! SQLite + FTS5 persistence adapter for Mako Notes (`%APPDATA%\MakoShell\notes.db`).
//!
//! Architecture decision note (pending review in PR 3 / `feat/notes-app-mvp`):
//! uses `rusqlite 0.44` (already bundled in `platform-windows`) with WAL mode and FTS5 for
//! instant search and incremental saves. Revisit SQLite vs atomic JSON/Markdown files if
//! external folder synchronization becomes a priority.

use std::path::{Path, PathBuf};

use notes_core::{
    Folder, FolderId, Note, NoteDoc, NoteId, RECENTLY_DELETED_RETENTION_SECS, SmartFolder,
    SmartFolderId, SortOrder,
};
use rusqlite::{Connection, params};

pub(crate) const DB_FILE: &str = "notes.db";
const SCHEMA_VERSION: i64 = 2;

/// Loaded snapshot of the user's notes database.
#[derive(Debug, Default)]
pub(crate) struct LoadedNotes {
    pub folders: Vec<Folder>,
    pub smart_folders: Vec<SmartFolder>,
    pub notes: Vec<Note>,
    pub next_note_id: NoteId,
    pub next_folder_id: FolderId,
    pub next_smart_folder_id: SmartFolderId,
    #[allow(dead_code)]
    pub set_aside: Option<PathBuf>,
}

/// Owned SQLite connection managing `notes.db`.
pub(crate) struct NotesDb {
    conn: Connection,
}

impl NotesDb {
    /// Opens (or creates) `notes.db` at `path`. If the existing file is corrupted, renames it to
    /// `notes.db.bad` instead of silently wiping user data.
    pub(crate) fn open(path: &Path) -> Result<(Self, Option<PathBuf>), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {e}"))?;
        }
        let conn = match Connection::open(path) {
            Ok(c) => c,
            Err(_) => {
                let bad = backup_bad(path);
                let c = Connection::open(path).map_err(|e| format!("sqlite open: {e}"))?;
                let mut db = Self { conn: c };
                db.init_schema()?;
                return Ok((db, bad));
            }
        };
        let mut db = Self { conn };
        if db.init_schema().is_err() {
            drop(db);
            let bad = backup_bad(path);
            let c = Connection::open(path).map_err(|e| format!("sqlite reopen: {e}"))?;
            let mut db = Self { conn: c };
            db.init_schema()?;
            return Ok((db, bad));
        }
        Ok((db, None))
    }

    /// Creates an ephemeral in-memory database (used by non-intrusive unit tests).
    #[cfg(test)]
    pub(crate) fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| format!("sqlite mem: {e}"))?;
        let mut db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "
                PRAGMA journal_mode = WAL;
                PRAGMA synchronous = NORMAL;
                PRAGMA foreign_keys = ON;

                CREATE TABLE IF NOT EXISTS meta (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS folders (
                    id INTEGER PRIMARY KEY,
                    parent_id INTEGER,
                    name TEXT NOT NULL,
                    sort_order INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL DEFAULT 0,
                    sort_override_json TEXT
                );

                CREATE TABLE IF NOT EXISTS notes (
                    id INTEGER PRIMARY KEY,
                    folder_id INTEGER,
                    title TEXT NOT NULL,
                    doc_json TEXT NOT NULL,
                    plain_text TEXT NOT NULL,
                    tags_json TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    modified_at INTEGER NOT NULL,
                    deleted_at INTEGER,
                    pinned INTEGER NOT NULL DEFAULT 0,
                    is_quick_note INTEGER NOT NULL DEFAULT 0,
                    locked INTEGER NOT NULL DEFAULT 0,
                    preview_attachment INTEGER
                );

                CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
                    note_id UNINDEXED,
                    title,
                    plain_text,
                    tags
                );

                CREATE TABLE IF NOT EXISTS smart_folders (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    json TEXT NOT NULL
                );
                ",
            )
            .map_err(|e| format!("init schema: {e}"))?;

        self.conn
            .execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![SCHEMA_VERSION.to_string()],
            )
            .map_err(|e| format!("write schema_version: {e}"))?;
        Ok(())
    }

    /// Loads every folder and note from the database.
    pub(crate) fn load_all(&self) -> Result<LoadedNotes, String> {
        let mut folders = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, parent_id, name, sort_order, created_at, sort_override_json
                     FROM folders ORDER BY sort_order ASC, id ASC",
                )
                .map_err(|e| format!("prepare folders: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    let sort_json: Option<String> = row.get(5)?;
                    let sort_override: Option<SortOrder> =
                        sort_json.and_then(|s| serde_json::from_str(&s).ok());
                    Ok(Folder {
                        id: row.get::<_, i64>(0)? as u64,
                        parent_id: row.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                        name: row.get(2)?,
                        sort_order: row.get(3)?,
                        created_at: row.get(4)?,
                        sort_override,
                    })
                })
                .map_err(|e| format!("query folders: {e}"))?;
            for item in rows {
                folders.push(item.map_err(|e| format!("folder row: {e}"))?);
            }
        }

        let mut notes = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, folder_id, title, doc_json, tags_json, created_at, modified_at,
                            deleted_at, pinned, is_quick_note, locked, preview_attachment
                     FROM notes ORDER BY modified_at DESC, id ASC",
                )
                .map_err(|e| format!("prepare notes: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    let doc_json: String = row.get(3)?;
                    let tags_json: String = row.get(4)?;
                    let is_enc = doc_json.starts_with(super::crypto::ENVELOPE_PREFIX);
                    let doc: NoteDoc = if is_enc {
                        NoteDoc::default()
                    } else {
                        serde_json::from_str(&doc_json).unwrap_or_default()
                    };
                    let tags: Vec<String> = if is_enc {
                        Vec::new()
                    } else {
                        serde_json::from_str(&tags_json).unwrap_or_default()
                    };
                    Ok(Note {
                        id: row.get::<_, i64>(0)? as u64,
                        folder_id: row.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                        title: row.get(2)?,
                        doc,
                        tags,
                        created_at: row.get(5)?,
                        modified_at: row.get(6)?,
                        deleted_at: row.get(7)?,
                        pinned: row.get::<_, i64>(8)? != 0,
                        is_quick_note: row.get::<_, i64>(9)? != 0,
                        locked: row.get::<_, i64>(10)? != 0 || is_enc,
                        preview_attachment: row.get::<_, Option<i64>>(11)?.map(|v| v as u64),
                    })
                })
                .map_err(|e| format!("query notes: {e}"))?;
            for item in rows {
                notes.push(item.map_err(|e| format!("note row: {e}"))?);
            }
        }

        let mut smart_folders = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT id, json FROM smart_folders ORDER BY id ASC")
                .map_err(|e| format!("prepare smart_folders: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    let id = row.get::<_, i64>(0)? as u64;
                    let raw: String = row.get(1)?;
                    let mut sf: SmartFolder = serde_json::from_str(&raw).unwrap_or_default();
                    sf.id = id;
                    Ok(sf)
                })
                .map_err(|e| format!("query smart_folders: {e}"))?;
            for item in rows {
                smart_folders.push(item.map_err(|e| format!("smart_folder row: {e}"))?);
            }
        }

        let next_note_id = notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        let next_folder_id = folders.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        let next_smart_folder_id = smart_folders.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        Ok(LoadedNotes {
            folders,
            smart_folders,
            notes,
            next_note_id,
            next_folder_id,
            next_smart_folder_id,
            set_aside: None,
        })
    }

    /// Upserts a note and keeps the FTS5 index synchronized (never indexing locked or deleted notes).
    pub(crate) fn save_note(&mut self, note: &Note) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin tx: {e}"))?;
        let doc_json =
            serde_json::to_string(&note.doc).map_err(|e| format!("serialize doc: {e}"))?;
        let tags_json =
            serde_json::to_string(&note.tags).map_err(|e| format!("serialize tags: {e}"))?;
        let plain_text = if note.locked {
            String::new()
        } else {
            note.doc.plain_text()
        };

        tx.execute(
            "INSERT INTO notes (
                id, folder_id, title, doc_json, plain_text, tags_json,
                created_at, modified_at, deleted_at, pinned, is_quick_note, locked, preview_attachment
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET
                folder_id = excluded.folder_id,
                title = excluded.title,
                doc_json = excluded.doc_json,
                plain_text = excluded.plain_text,
                tags_json = excluded.tags_json,
                created_at = excluded.created_at,
                modified_at = excluded.modified_at,
                deleted_at = excluded.deleted_at,
                pinned = excluded.pinned,
                is_quick_note = excluded.is_quick_note,
                locked = excluded.locked,
                preview_attachment = excluded.preview_attachment",
            params![
                note.id as i64,
                note.folder_id.map(|v| v as i64),
                note.title,
                doc_json,
                plain_text,
                tags_json,
                note.created_at,
                note.modified_at,
                note.deleted_at,
                i64::from(note.pinned),
                i64::from(note.is_quick_note),
                i64::from(note.locked),
                note.preview_attachment.map(|v| v as i64),
            ],
        )
        .map_err(|e| format!("upsert note: {e}"))?;

        tx.execute(
            "DELETE FROM notes_fts WHERE note_id = ?1",
            params![note.id as i64],
        )
        .map_err(|e| format!("delete fts: {e}"))?;

        if !note.is_deleted() && !note.locked {
            tx.execute(
                "INSERT INTO notes_fts (note_id, title, plain_text, tags) VALUES (?1, ?2, ?3, ?4)",
                params![
                    note.id as i64,
                    note.title,
                    plain_text,
                    note.tags.join(" "),
                ],
            )
            .map_err(|e| format!("insert fts: {e}"))?;
        }

        tx.commit().map_err(|e| format!("commit note tx: {e}"))?;
        Ok(())
    }

    /// Reads the vault JSON verifier from `meta` (`'lock_vault'`), if configured.
    pub(crate) fn load_vault(&self) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = 'lock_vault'", [], |r| r.get(0))
            .ok()
    }

    /// Persists the vault JSON verifier into `meta` (`'lock_vault'`).
    pub(crate) fn save_vault(&mut self, json: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO meta (key, value) VALUES ('lock_vault', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![json],
            )
            .map_err(|e| format!("save vault: {e}"))?;
        Ok(())
    }

    /// Writes an encrypted `MAKOENC1:` envelope into `notes.doc_json` with empty `plain_text`/tags
    /// and removes the note from FTS5 so zero sensitive text leaks on disk.
    pub(crate) fn save_encrypted_note(
        &mut self,
        note: &Note,
        encrypted_doc_json: &str,
    ) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| format!("begin tx: {e}"))?;
        tx.execute(
            "UPDATE notes SET doc_json = ?1, plain_text = '', tags_json = '[]', locked = 1, modified_at = ?2
             WHERE id = ?3",
            params![encrypted_doc_json, note.modified_at, note.id as i64],
        )
        .map_err(|e| format!("update encrypted note: {e}"))?;
        tx.execute("DELETE FROM notes_fts WHERE note_id = ?1", params![note.id as i64])
            .map_err(|e| format!("delete fts: {e}"))?;
        tx.commit().map_err(|e| format!("commit encrypted note: {e}"))?;
        Ok(())
    }

    /// Reads raw `doc_json` directly from SQLite (used when decrypting a locked note).
    pub(crate) fn load_raw_doc_json(&self, note_id: NoteId) -> Option<String> {
        self.conn
            .query_row(
                "SELECT doc_json FROM notes WHERE id = ?1",
                params![note_id as i64],
                |r| r.get(0),
            )
            .ok()
    }

    pub(crate) fn delete_note_permanently(&mut self, note_id: NoteId) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin delete tx: {e}"))?;
        tx.execute(
            "DELETE FROM notes_fts WHERE note_id = ?1",
            params![note_id as i64],
        )
        .map_err(|e| format!("delete fts: {e}"))?;
        tx.execute("DELETE FROM notes WHERE id = ?1", params![note_id as i64])
            .map_err(|e| format!("delete note: {e}"))?;
        tx.commit().map_err(|e| format!("commit delete tx: {e}"))?;
        Ok(())
    }

    pub(crate) fn save_folder(&mut self, folder: &Folder) -> Result<(), String> {
        let sort_json = folder
            .sort_override
            .and_then(|s| serde_json::to_string(&s).ok());
        self.conn
            .execute(
                "INSERT INTO folders (id, parent_id, name, sort_order, created_at, sort_override_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                    parent_id = excluded.parent_id,
                    name = excluded.name,
                    sort_order = excluded.sort_order,
                    sort_override_json = excluded.sort_override_json",
                params![
                    folder.id as i64,
                    folder.parent_id.map(|v| v as i64),
                    folder.name,
                    folder.sort_order,
                    folder.created_at,
                    sort_json,
                ],
            )
            .map_err(|e| format!("upsert folder: {e}"))?;
        Ok(())
    }

    pub(crate) fn delete_folder(&mut self, folder_id: FolderId) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin folder delete tx: {e}"))?;
        tx.execute(
            "UPDATE notes SET folder_id = NULL WHERE folder_id = ?1",
            params![folder_id as i64],
        )
        .map_err(|e| format!("detach folder notes: {e}"))?;
        tx.execute(
            "UPDATE folders SET parent_id = NULL WHERE parent_id = ?1",
            params![folder_id as i64],
        )
        .map_err(|e| format!("detach child folders: {e}"))?;
        tx.execute("DELETE FROM folders WHERE id = ?1", params![folder_id as i64])
            .map_err(|e| format!("delete folder: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit folder delete tx: {e}"))?;
        Ok(())
    }

    pub(crate) fn save_smart_folder(&mut self, sf: &SmartFolder) -> Result<(), String> {
        let json = serde_json::to_string(sf).map_err(|e| format!("serialize smart folder: {e}"))?;
        self.conn
            .execute(
                "INSERT INTO smart_folders (id, name, json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET name = excluded.name, json = excluded.json",
                params![sf.id as i64, sf.name, json],
            )
            .map_err(|e| format!("upsert smart_folder: {e}"))?;
        Ok(())
    }

    pub(crate) fn delete_smart_folder(&mut self, id: SmartFolderId) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM smart_folders WHERE id = ?1", params![id as i64])
            .map_err(|e| format!("delete smart_folder: {e}"))?;
        Ok(())
    }

    /// Removes notes whose `deleted_at` is older than 30 days. Returns deleted ids.
    pub(crate) fn purge_expired_deleted(&mut self, now_secs: i64) -> Result<Vec<NoteId>, String> {
        let cutoff = now_secs.saturating_sub(RECENTLY_DELETED_RETENTION_SECS);
        let mut ids = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT id FROM notes WHERE deleted_at IS NOT NULL AND deleted_at <= ?1")
                .map_err(|e| format!("prepare purge: {e}"))?;
            let rows = stmt
                .query_map(params![cutoff], |row| row.get::<_, i64>(0))
                .map_err(|e| format!("query purge: {e}"))?;
            for r in rows {
                ids.push(r.map_err(|e| format!("purge row: {e}"))? as u64);
            }
        }
        for &id in &ids {
            self.delete_note_permanently(id)?;
        }
        Ok(ids)
    }

    /// Queries FTS5 with prefix matching (returns ranked note ids).
    pub(crate) fn search_fts(&self, query: &str) -> Vec<NoteId> {
        let tokens: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .map(|t| format!("\"{t}\"*"))
            .collect();
        if tokens.is_empty() {
            return Vec::new();
        }
        let expr = tokens.join(" AND ");
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT note_id FROM notes_fts WHERE notes_fts MATCH ?1 ORDER BY rank LIMIT 200",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![expr], |row| row.get::<_, i64>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).map(|v| v as u64).collect()
    }
}

fn backup_bad(path: &Path) -> Option<PathBuf> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bad");
    let bad = path.with_file_name(name);
    let _ = std::fs::remove_file(&bad);
    std::fs::rename(path, &bad).ok().map(|()| bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use notes_core::{ParagraphKind, markdown_to_doc};

    #[test]
    fn sqlite_round_trip_fts5_and_locked_exclusion_work() {
        let mut db = NotesDb::open_in_memory().unwrap();
        let folder = Folder {
            id: 1,
            parent_id: None,
            name: "Recipes".into(),
            sort_order: 0,
            created_at: 100,
            sort_override: None,
        };
        db.save_folder(&folder).unwrap();

        let mut open = Note::new(1, Some(1), ParagraphKind::Title, 200);
        open.doc = markdown_to_doc("# Strawberry Salad\nPretzels and cream cheese #dessert");
        open.sync_derived_metadata();
        db.save_note(&open).unwrap();

        let mut locked = Note::new(2, Some(1), ParagraphKind::Title, 210);
        locked.doc = markdown_to_doc("# Vault\nsecret pretzels recipe");
        locked.sync_derived_metadata();
        locked.locked = true;
        db.save_note(&locked).unwrap();

        let loaded = db.load_all().unwrap();
        assert_eq!(loaded.folders.len(), 1);
        assert_eq!(loaded.notes.len(), 2);
        assert_eq!(loaded.next_note_id, 3);
        assert_eq!(loaded.next_folder_id, 2);

        // FTS5 finds open note, excludes locked note.
        assert_eq!(db.search_fts("pretz"), vec![1]);

        // Purging expired deleted notes removes them from both tables and FTS.
        let mut expired = open.clone();
        expired.deleted_at = Some(100);
        db.save_note(&expired).unwrap();
        let purged = db
            .purge_expired_deleted(100 + RECENTLY_DELETED_RETENTION_SECS + 5)
            .unwrap();
        assert_eq!(purged, vec![1]);
        assert!(db.search_fts("pretz").is_empty());
    }
}
