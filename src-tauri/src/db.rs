//! Local persistence: `%LOCALAPPDATA%\SovereignAI\sovereign.db` (SQLite).
//!
//! - **threads / messages**: saved chats. The orchestrator writes each user message,
//!   assistant reply, command-result batch, error and note as it happens, so a chat is kept
//!   even if the app closes mid-reply.
//! - **audit_log**: every command that went through the safety gate (run, blocked, rejected
//!   or expired) and every command typed in the console, with tier, outcome and timing.
//! - **prefs**: small UI choices (active provider, quick-bar docking, sidebar state).
//!
//! Provider settings and API keys are *not* stored here; they stay in `providers.json`,
//! where keys are DPAPI-encrypted.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

/// Schema migrations; `PRAGMA user_version` records how many have been applied.
const MIGRATIONS: &[&str] = &[r#"
CREATE TABLE threads (
    id          TEXT PRIMARY KEY,
    title       TEXT NOT NULL,
    provider    TEXT NOT NULL,
    model       TEXT NOT NULL DEFAULT '',
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE TABLE messages (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id   TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    role        TEXT NOT NULL,
    content     TEXT NOT NULL,
    provider    TEXT,
    model       TEXT,
    meta        TEXT,
    created_at  INTEGER NOT NULL
);
CREATE INDEX messages_by_thread ON messages(thread_id, id);
CREATE INDEX threads_by_update ON threads(updated_at DESC);
CREATE TABLE audit_log (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    ts          INTEGER NOT NULL,
    run_id      TEXT NOT NULL,
    source      TEXT NOT NULL,
    command     TEXT NOT NULL,
    tier        TEXT,
    read_only   INTEGER,
    status      TEXT NOT NULL,
    exit_code   INTEGER,
    duration_ms INTEGER,
    reasons     TEXT NOT NULL DEFAULT '[]',
    notes       TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX audit_by_time ON audit_log(ts DESC);
CREATE TABLE prefs (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL
);
"#];

pub struct Db(Mutex<Connection>);

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSummary {
    pub id: String,
    pub title: String,
    pub provider: String,
    pub model: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub message_count: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StoredMessage {
    pub id: i64,
    pub role: String,
    pub content: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub meta: Option<Value>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDetail {
    pub thread: ThreadSummary,
    pub messages: Vec<StoredMessage>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub ts: i64,
    pub run_id: String,
    pub source: String,
    pub command: String,
    pub tier: Option<String>,
    pub read_only: Option<bool>,
    pub status: String,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub reasons: Vec<String>,
    pub notes: Vec<String>,
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn default_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("SovereignAI").join("sovereign.db")
}

/// A chat title from the first user message: first line, at most 60 characters.
pub fn title_from(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("New chat");
    if line.chars().count() > 60 {
        format!("{}…", line.chars().take(59).collect::<String>().trim_end())
    } else {
        line.to_string()
    }
}

impl Db {
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("could not open {}: {e}", path.display()))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        Self::init(Connection::open_in_memory().map_err(|e| e.to_string())?)
    }

    /// Opens the default database; if that fails (disk full, locked), falls back to an
    /// in-memory database so the app still runs, and reports why.
    pub fn open_default() -> (Self, Option<String>) {
        match Self::open(&default_path()) {
            Ok(db) => (db, None),
            Err(e) => (Self::open_in_memory().expect("in-memory SQLite"), Some(e)),
        }
    }

    fn init(conn: Connection) -> Result<Self, String> {
        let e = |e: rusqlite::Error| e.to_string();
        conn.busy_timeout(std::time::Duration::from_secs(3)).map_err(e)?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(e)?;
        // WAL keeps reads fast while a reply is being written; harmless for :memory:.
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(e)?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            conn.execute_batch(&format!("BEGIN;\n{sql}\nPRAGMA user_version = {};\nCOMMIT;", i + 1))
                .map_err(|err| format!("database migration {} failed: {err}", i + 1))?;
        }
        Ok(Self(Mutex::new(conn)))
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Creates the thread if new; otherwise records the provider/model now in use.
    pub fn ensure_thread(&self, id: &str, first_message: &str, provider: &str, model: &str) -> Result<(), String> {
        let now = now_ms();
        self.conn()
            .execute(
                "INSERT INTO threads (id, title, provider, model, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(id) DO UPDATE SET provider = excluded.provider, model = excluded.model,
                                               updated_at = excluded.updated_at",
                params![id, title_from(first_message), provider, model, now],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn append_message(
        &self,
        thread_id: &str,
        role: &str,
        content: &str,
        provider: Option<&str>,
        model: Option<&str>,
        meta: Option<&Value>,
    ) -> Result<i64, String> {
        let now = now_ms();
        let conn = self.conn();
        conn.execute(
            "INSERT INTO messages (thread_id, role, content, provider, model, meta, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![thread_id, role, content, provider, model, meta.map(Value::to_string), now],
        )
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        conn.execute("UPDATE threads SET updated_at = ?2 WHERE id = ?1", params![thread_id, now])
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// Most recent first. `query` matches titles and message text.
    pub fn list_threads(&self, query: Option<&str>, limit: u32) -> Result<Vec<ThreadSummary>, String> {
        let conn = self.conn();
        let pattern = query.map(str::trim).filter(|q| !q.is_empty()).map(|q| {
            // `!` escapes LIKE's wildcards so a search for "100%" or "_" is literal.
            format!("%{}%", q.replace('!', "!!").replace('%', "!%").replace('_', "!_"))
        });
        let mut stmt = conn
            .prepare(
                "SELECT t.id, t.title, t.provider, t.model, t.created_at, t.updated_at,
                        (SELECT COUNT(*) FROM messages m WHERE m.thread_id = t.id)
                 FROM threads t
                 WHERE ?1 IS NULL
                    OR t.title LIKE ?1 ESCAPE '!'
                    OR EXISTS (SELECT 1 FROM messages m WHERE m.thread_id = t.id AND m.content LIKE ?1 ESCAPE '!')
                 ORDER BY t.updated_at DESC
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![pattern, limit], |r| {
                Ok(ThreadSummary {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    provider: r.get(2)?,
                    model: r.get(3)?,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                    message_count: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn load_thread(&self, id: &str) -> Result<Option<ThreadDetail>, String> {
        let conn = self.conn();
        let thread = conn
            .query_row(
                "SELECT id, title, provider, model, created_at, updated_at,
                        (SELECT COUNT(*) FROM messages m WHERE m.thread_id = t.id)
                 FROM threads t WHERE id = ?1",
                params![id],
                |r| {
                    Ok(ThreadSummary {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        provider: r.get(2)?,
                        model: r.get(3)?,
                        created_at: r.get(4)?,
                        updated_at: r.get(5)?,
                        message_count: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(thread) = thread else { return Ok(None) };
        let mut stmt = conn
            .prepare(
                "SELECT id, role, content, provider, model, meta, created_at
                 FROM messages WHERE thread_id = ?1 ORDER BY id",
            )
            .map_err(|e| e.to_string())?;
        let messages = stmt
            .query_map(params![id], |r| {
                let meta: Option<String> = r.get(5)?;
                Ok(StoredMessage {
                    id: r.get(0)?,
                    role: r.get(1)?,
                    content: r.get(2)?,
                    provider: r.get(3)?,
                    model: r.get(4)?,
                    meta: meta.and_then(|m| serde_json::from_str(&m).ok()),
                    created_at: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(Some(ThreadDetail { thread, messages }))
    }

    pub fn rename_thread(&self, id: &str, title: &str) -> Result<bool, String> {
        let title = title.trim();
        if title.is_empty() {
            return Err("A title can't be empty.".into());
        }
        self.conn()
            .execute("UPDATE threads SET title = ?2 WHERE id = ?1", params![id, title])
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    }

    /// Deletes the thread and (by cascade) its messages.
    pub fn delete_thread(&self, id: &str) -> Result<bool, String> {
        self.conn()
            .execute("DELETE FROM threads WHERE id = ?1", params![id])
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    }

    pub fn log_audit(&self, e: &AuditEntry) -> Result<i64, String> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO audit_log (ts, run_id, source, command, tier, read_only, status, exit_code, duration_ms, reasons, notes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                if e.ts > 0 { e.ts } else { now_ms() },
                e.run_id,
                e.source,
                e.command,
                e.tier,
                e.read_only,
                e.status,
                e.exit_code,
                e.duration_ms.map(|d| d as i64),
                serde_json::to_string(&e.reasons).unwrap_or_else(|_| "[]".into()),
                serde_json::to_string(&e.notes).unwrap_or_else(|_| "[]".into()),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_audit(&self, limit: u32) -> Result<Vec<AuditEntry>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT id, ts, run_id, source, command, tier, read_only, status, exit_code, duration_ms, reasons, notes
                 FROM audit_log ORDER BY ts DESC, id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit], |r| {
                let list = |s: String| serde_json::from_str::<Vec<String>>(&s).unwrap_or_default();
                Ok(AuditEntry {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    run_id: r.get(2)?,
                    source: r.get(3)?,
                    command: r.get(4)?,
                    tier: r.get(5)?,
                    read_only: r.get(6)?,
                    status: r.get(7)?,
                    exit_code: r.get(8)?,
                    duration_ms: r.get::<_, Option<i64>>(9)?.map(|d| d as u64),
                    reasons: list(r.get(10)?),
                    notes: list(r.get(11)?),
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn get_pref(&self, key: &str) -> Option<String> {
        self.conn()
            .query_row("SELECT value FROM prefs WHERE key = ?1", params![key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn all_prefs(&self) -> Result<std::collections::HashMap<String, String>, String> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT key, value FROM prefs").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn delete_pref(&self, key: &str) -> Result<(), String> {
        self.conn().execute("DELETE FROM prefs WHERE key = ?1", params![key]).map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn set_pref(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn()
            .execute(
                "INSERT INTO prefs (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// `PRAGMA quick_check` plus row counts, for the self-test. Changes nothing.
    pub fn health(&self) -> Result<(i64, i64, i64), String> {
        let conn = self.conn();
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if check != "ok" {
            return Err(format!("integrity check: {check}"));
        }
        let count = |table: &str| -> Result<i64, String> {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).map_err(|e| e.to_string())
        };
        Ok((count("threads")?, count("messages")?, count("audit_log")?))
    }
}

// ---------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------

#[tauri::command]
pub fn history_list(db: State<'_, Db>, query: Option<String>, limit: Option<u32>) -> Result<Vec<ThreadSummary>, String> {
    db.list_threads(query.as_deref(), limit.unwrap_or(200))
}

#[tauri::command]
pub fn history_load(db: State<'_, Db>, id: String) -> Result<ThreadDetail, String> {
    db.load_thread(&id)?.ok_or_else(|| "That chat no longer exists.".into())
}

#[tauri::command]
pub fn history_rename(db: State<'_, Db>, id: String, title: String) -> Result<bool, String> {
    db.rename_thread(&id, &title)
}

#[tauri::command]
pub fn history_delete(db: State<'_, Db>, id: String) -> Result<bool, String> {
    let deleted = db.delete_thread(&id)?;
    let _ = db.delete_pref(&crate::orchestrator::always_confirm_pref(&id));
    Ok(deleted)
}

#[tauri::command]
pub fn audit_list(db: State<'_, Db>, limit: Option<u32>) -> Result<Vec<AuditEntry>, String> {
    db.list_audit(limit.unwrap_or(200))
}

#[tauri::command]
pub fn get_prefs(db: State<'_, Db>) -> Result<std::collections::HashMap<String, String>, String> {
    db.all_prefs()
}

#[tauri::command]
pub fn set_pref(db: State<'_, Db>, key: String, value: String) -> Result<(), String> {
    if key.len() > 64 || value.len() > 4096 {
        return Err("preference too large".into());
    }
    // Safety and graphics settings have their own commands; the window can't loosen them here.
    const PROTECTED: &[&str] = &["chat.alwaysConfirm.", crate::graphics::PREF_MODE];
    if PROTECTED.iter().any(|p| key.starts_with(p)) {
        return Err(format!("{key} can't be changed this way."));
    }
    db.set_pref(&key, &value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn threads_messages_round_trip_newest_first() {
        let db = Db::open_in_memory().unwrap();
        db.ensure_thread("t1", "Why is my GPU fan loud?\nmore", "gemini", "gemini-4-neon-high").unwrap();
        db.append_message("t1", "user", "Why is my GPU fan loud?", None, None, None).unwrap();
        let meta = json!([{ "proposalId": "cmd-1", "status": "completed", "command": "Get-Process" }]);
        db.append_message("t1", "tool", "report", None, None, Some(&meta)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        db.ensure_thread("t2", "Check disks", "claude", "").unwrap();
        db.append_message("t2", "user", "Check disks", None, None, None).unwrap();

        let list = db.list_threads(None, 10).unwrap();
        assert_eq!(list.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["t2", "t1"]);
        assert_eq!(list[1].title, "Why is my GPU fan loud?");
        assert_eq!(list[1].message_count, 2);

        let t1 = db.load_thread("t1").unwrap().unwrap();
        assert_eq!(t1.thread.model, "gemini-4-neon-high");
        assert_eq!(t1.messages[1].meta.as_ref().unwrap()[0]["command"], "Get-Process");
        assert!(db.load_thread("nope").unwrap().is_none());
    }

    #[test]
    fn search_matches_titles_and_message_text_literally() {
        let db = Db::open_in_memory().unwrap();
        db.ensure_thread("a", "Docker on WSL", "claude", "").unwrap();
        db.ensure_thread("b", "Game stutter", "claude", "").unwrap();
        db.append_message("b", "assistant", "Your 100% disk usage is the cause", None, None, None).unwrap();
        let ids = |q: &str| db.list_threads(Some(q), 10).unwrap().into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids("docker"), ["a"]);
        assert_eq!(ids("100%"), ["b"]);
        assert!(ids("_").is_empty(), "LIKE wildcards must be escaped");
    }

    #[test]
    fn delete_cascades_and_rename_validates() {
        let db = Db::open_in_memory().unwrap();
        db.ensure_thread("t", "x", "claude", "").unwrap();
        db.append_message("t", "user", "x", None, None, None).unwrap();
        assert!(db.rename_thread("t", "  Renamed ").unwrap());
        assert!(db.rename_thread("t", " ").is_err());
        assert!(db.delete_thread("t").unwrap());
        assert_eq!(db.health().unwrap(), (0, 0, 0));
    }

    #[test]
    fn audit_log_and_prefs() {
        let db = Db::open_in_memory().unwrap();
        let entry = AuditEntry {
            run_id: "cmd-1".into(),
            source: "chat:r1".into(),
            command: "Stop-Service Spooler".into(),
            tier: Some("confirm".into()),
            read_only: Some(false),
            status: "rejected".into(),
            reasons: vec!["not read-only".into()],
            ..Default::default()
        };
        db.log_audit(&entry).unwrap();
        let got = db.list_audit(10).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].status, "rejected");
        assert_eq!(got[0].reasons, ["not read-only"]);

        assert_eq!(db.get_pref("activeProvider"), None);
        db.set_pref("activeProvider", "gemini").unwrap();
        db.set_pref("activeProvider", "xai").unwrap();
        assert_eq!(db.get_pref("activeProvider").as_deref(), Some("xai"));
    }

    #[test]
    fn migrations_are_idempotent_on_reopen() {
        let dir = std::env::temp_dir().join(format!("sovereign-db-{}", std::process::id()));
        let path = dir.join("t.db");
        {
            let db = Db::open(&path).unwrap();
            db.ensure_thread("t", "keep me", "claude", "").unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.list_threads(None, 10).unwrap()[0].title, "keep me");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn titles_are_trimmed_to_one_short_line() {
        assert_eq!(title_from("\n  hello there \nsecond"), "hello there");
        assert_eq!(title_from(&"x".repeat(100)).chars().count(), 60);
    }
}
