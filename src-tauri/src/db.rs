//! Local SQLite cache: folders, message headers/previews and bodies.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};

use crate::models::{
    Addr, AttachmentInfo, Contact, Folder, ListRequest, MessageSummary, OutboxItem, View,
};

/// (draft id, json, when saved, last error) of a draft that waits for the server.
pub type WaitingRow = (String, String, i64, Option<String>);

pub struct Db(Mutex<Connection>);

/// Folder as returned by the server, before it is stored.
pub struct FolderRow {
    pub path: String,
    pub name: String,
    pub role: Option<String>,
    pub selectable: bool,
    pub depth: u32,
    pub sort: u32,
    pub unseen: Option<u32>,
    pub total: Option<u32>,
}

/// A freshly fetched message header.
#[derive(Clone)]
pub struct NewMessage {
    pub uid: u32,
    pub message_id: String,
    pub in_reply_to: String,
    pub references: String,
    pub subject: String,
    pub from: Addr,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub date: i64,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub has_attachments: bool,
    pub preview: String,
    pub size: u32,
}

/// Parsed body stored once the message was opened.
pub struct Body {
    pub html: Option<String>,
    pub text: Option<String>,
    pub attachments: Vec<AttachmentInfo>,
    pub cc: Vec<Addr>,
    pub reply_to: Vec<Addr>,
    pub has_remote: bool,
    /// It holds an invitation (a text/calendar part).
    pub invite: bool,
    /// OpenPGP: "encrypted", "signed", "key" (a key came with it) or "".
    pub pgp: String,
}

/// Where a cached message lives on the server.
#[derive(Clone)]
pub struct Location {
    pub id: i64,
    pub account_id: String,
    pub folder: String,
    pub uid: u32,
    pub seen: bool,
}

/// A search by an AI program (see `Db::find`).
#[derive(Debug, Default)]
pub struct Find {
    /// Mailboxes it may look in.
    pub accounts: Vec<String>,
    /// (account, folder); none: every folder but copies, Trash and Spam.
    pub folders: Vec<(String, String)>,
    pub words: Vec<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Milliseconds since the epoch.
    pub since: Option<i64>,
    pub before: Option<i64>,
    pub unread: Option<bool>,
    pub flagged: Option<bool>,
    pub attachments: Option<bool>,
    /// Messages a server search found for the words (their text is not cached):
    /// they count as matching the words, also in a copy folder.
    pub found: Vec<i64>,
    /// Any of the words is enough (an AI's question about the mail).
    pub any: bool,
    /// Only messages with this label (its id).
    pub label: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

/// What the outbox needs to send a queued message.
pub struct Queued {
    pub account_id: String,
    pub subject: String,
    pub to_text: String,
    pub env_from: String,
    pub env_to: Vec<String>,
    pub raw: Vec<u8>,
    pub replied_src: Option<i64>,
}

pub struct Headers {
    pub message_id: String,
    pub in_reply_to: String,
    pub references: String,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS folders (
  account_id TEXT NOT NULL,
  path TEXT NOT NULL,
  name TEXT NOT NULL,
  role TEXT,
  selectable INTEGER NOT NULL DEFAULT 1,
  depth INTEGER NOT NULL DEFAULT 0,
  sort INTEGER NOT NULL DEFAULT 0,
  unseen INTEGER NOT NULL DEFAULT 0,
  total INTEGER NOT NULL DEFAULT 0,
  uidvalidity INTEGER,
  PRIMARY KEY (account_id, path)
);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL,
  folder TEXT NOT NULL,
  uid INTEGER NOT NULL,
  message_id TEXT NOT NULL DEFAULT '',
  in_reply_to TEXT NOT NULL DEFAULT '',
  refs TEXT NOT NULL DEFAULT '',
  subject TEXT NOT NULL DEFAULT '',
  from_name TEXT NOT NULL DEFAULT '',
  from_addr TEXT NOT NULL DEFAULT '',
  to_json TEXT NOT NULL DEFAULT '[]',
  cc_json TEXT NOT NULL DEFAULT '[]',
  date INTEGER NOT NULL DEFAULT 0,
  seen INTEGER NOT NULL DEFAULT 0,
  flagged INTEGER NOT NULL DEFAULT 0,
  answered INTEGER NOT NULL DEFAULT 0,
  has_attachments INTEGER NOT NULL DEFAULT 0,
  preview TEXT NOT NULL DEFAULT '',
  size INTEGER NOT NULL DEFAULT 0,
  -- Found by a server search outside the synced window of its folder: it
  -- does not move the window's bounds.
  extra INTEGER NOT NULL DEFAULT 0,
  UNIQUE (account_id, folder, uid)
);
CREATE INDEX IF NOT EXISTS idx_messages_folder_date ON messages (account_id, folder, date DESC);
CREATE INDEX IF NOT EXISTS idx_messages_date ON messages (date DESC);
CREATE INDEX IF NOT EXISTS idx_messages_from ON messages (from_addr);
CREATE TABLE IF NOT EXISTS outbox (
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL,
  created INTEGER NOT NULL,
  subject TEXT NOT NULL,
  to_text TEXT NOT NULL,
  env_from TEXT NOT NULL,
  env_to_json TEXT NOT NULL,
  raw BLOB NOT NULL,
  replied_src INTEGER,
  attempts INTEGER NOT NULL DEFAULT 0,
  error TEXT,
  failed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS drafts (
  draft_id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  json TEXT NOT NULL,
  updated INTEGER NOT NULL,
  error TEXT
);
CREATE TABLE IF NOT EXISTS labels (
  account_id TEXT NOT NULL,
  msg_key TEXT NOT NULL,
  label TEXT NOT NULL,
  PRIMARY KEY (account_id, msg_key, label)
);
CREATE INDEX IF NOT EXISTS idx_labels_label ON labels (label);
CREATE TABLE IF NOT EXISTS ai_notes (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  created INTEGER NOT NULL,
  title TEXT NOT NULL,
  text TEXT NOT NULL,
  refs_json TEXT NOT NULL DEFAULT '[]',
  -- The summary an issue belongs to.
  digest_id TEXT NOT NULL DEFAULT ''
);
-- AI chats, each about a place: a letter (its account and MSG_KEY, so a
-- moved letter keeps them), one mailbox (its account, no key) or all mail
-- (both empty). A place has as many as topics were started; the id is the
-- page's, made when a chat starts.
CREATE TABLE IF NOT EXISTS ai_threads (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  msg_key TEXT NOT NULL,
  updated INTEGER NOT NULL,
  turns_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ai_threads_place ON ai_threads(account_id, msg_key, updated);
-- The AI journal: what an AI rule or an AI program (MCP) did with a letter.
-- The letter is known by account and MSG_KEY, so the line outlives a move or
-- a delete; from and subject are kept for when it is gone.
CREATE TABLE IF NOT EXISTS ai_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  by TEXT NOT NULL,
  who TEXT NOT NULL,
  who_name TEXT NOT NULL,
  ai TEXT NOT NULL DEFAULT '',
  account_id TEXT NOT NULL DEFAULT '',
  msg_key TEXT NOT NULL DEFAULT '',
  folder TEXT NOT NULL DEFAULT '',
  from_ TEXT NOT NULL DEFAULT '',
  subject TEXT NOT NULL DEFAULT '',
  answer TEXT NOT NULL DEFAULT '',
  actions_json TEXT NOT NULL DEFAULT '[]',
  error TEXT,
  undone INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_ai_log_at ON ai_log (at);
CREATE INDEX IF NOT EXISTS idx_ai_log_key ON ai_log (account_id, msg_key);
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS bodies (
  msg_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
  html TEXT,
  text TEXT,
  attachments_json TEXT NOT NULL DEFAULT '[]',
  reply_to_json TEXT NOT NULL DEFAULT '[]',
  has_remote INTEGER NOT NULL DEFAULT 0,
  invite INTEGER NOT NULL DEFAULT 0,
  pgp TEXT NOT NULL DEFAULT ''
);
"#;

/// Full-text index of the cache (added 11.12.2026): subject, people, and the
/// preview or, once downloaded, the whole text. Contentless: the words are not
/// stored twice, only the index. Rows follow `messages` through triggers; the
/// text of a downloaded body goes in from `save_body`.
const FTS_SCHEMA: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS msg_fts USING fts5(
  subject, people, body,
  content = '', contentless_delete = 1,
  tokenize = 'unicode61 remove_diacritics 2', prefix = '2 3'
);
CREATE TRIGGER IF NOT EXISTS msg_fts_ins AFTER INSERT ON messages BEGIN
  INSERT INTO msg_fts (rowid, subject, people, body)
  VALUES (new.id, new.subject,
    new.from_name || ' ' || new.from_addr || ' ' ||
      COALESCE((SELECT group_concat(COALESCE(json_extract(j.value, '$.name'), '') || ' ' ||
        COALESCE(json_extract(j.value, '$.address'), ''), ' ') FROM json_each(new.to_json) j), '') || ' ' ||
      COALESCE((SELECT group_concat(COALESCE(json_extract(j.value, '$.name'), '') || ' ' ||
        COALESCE(json_extract(j.value, '$.address'), ''), ' ') FROM json_each(new.cc_json) j), ''),
    new.preview);
END;
CREATE TRIGGER IF NOT EXISTS msg_fts_del AFTER DELETE ON messages BEGIN
  DELETE FROM msg_fts WHERE rowid = old.id;
END;
"#;

/// The people of a message as the index has them (`m` is the messages row).
const FTS_PEOPLE: &str = "m.from_name || ' ' || m.from_addr || ' ' ||
  COALESCE((SELECT group_concat(COALESCE(json_extract(j.value, '$.name'), '') || ' ' ||
    COALESCE(json_extract(j.value, '$.address'), ''), ' ') FROM json_each(m.to_json) j), '') || ' ' ||
  COALESCE((SELECT group_concat(COALESCE(json_extract(j.value, '$.name'), '') || ' ' ||
    COALESCE(json_extract(j.value, '$.address'), ''), ' ') FROM json_each(m.cc_json) j), '')";

/// Characters of a message's text that go into the index.
const FTS_TEXT_MAX: usize = 200_000;

/// The words typed into the search as an FTS5 query: every word must be there,
/// each also as the start of a longer one ("кукуруз" finds "кукурузник").
/// None if nothing searchable is left.
pub fn fts_query(input: &str) -> Option<String> {
    let words: Vec<String> = input
        .split_whitespace()
        .map(|w| w.replace('"', ""))
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{w}\"*"))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// What goes into the index for a downloaded body.
fn fts_text(body: &Body) -> String {
    let text = match (&body.text, &body.html) {
        (Some(t), _) if !t.trim().is_empty() => t.clone(),
        (_, Some(h)) => crate::mailparse::html_to_text(h),
        _ => String::new(),
    };
    text.chars().take(FTS_TEXT_MAX).collect()
}

/// Roles that duplicate messages living elsewhere (Gmail "All Mail" etc.).
const DUP_ROLES: &str = "('all','flagged','important')";

/// What labels are attached to: the Message-ID, so they outlive a cleared
/// cache and stay with the message when it moves to another folder.
const MSG_KEY: &str = "COALESCE(NULLIF(m.message_id, ''), 'u:' || m.folder || '/' || m.uid)";

const SUMMARY_COLS: &str =
    "m.id, m.account_id, m.folder, m.uid, m.subject, m.from_name, m.from_addr, \
     m.to_json, m.date, m.seen, m.flagged, m.answered, m.has_attachments, m.preview, \
     (SELECT group_concat(l.label, ',') FROM labels l WHERE l.account_id = m.account_id \
       AND l.msg_key = COALESCE(NULLIF(m.message_id, ''), 'u:' || m.folder || '/' || m.uid))";

fn summary_from_row(r: &Row) -> rusqlite::Result<MessageSummary> {
    let to_json: String = r.get(7)?;
    Ok(MessageSummary {
        id: r.get(0)?,
        account_id: r.get(1)?,
        folder: r.get(2)?,
        uid: r.get(3)?,
        subject: r.get(4)?,
        from: Addr {
            name: r.get(5)?,
            address: r.get(6)?,
        },
        to: serde_json::from_str(&to_json).unwrap_or_default(),
        date: r.get(8)?,
        seen: r.get(9)?,
        flagged: r.get(10)?,
        answered: r.get(11)?,
        has_attachments: r.get(12)?,
        preview: r.get(13)?,
        labels: r
            .get::<_, Option<String>>(14)?
            .map(|l| l.split(',').map(str::to_string).collect())
            .unwrap_or_default(),
    })
}

/// A note an AI wrote: a daily summary, say.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: i64,
    pub kind: String,
    /// Unix milliseconds.
    pub created: i64,
    pub title: String,
    pub text: String,
    /// Messages it is about (ids in the cache).
    pub refs: Vec<i64>,
    /// The summary that wrote it, of `Settings::digests`.
    pub digest_id: String,
}

/// A line of the AI journal.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub id: i64,
    /// Unix milliseconds.
    pub at: i64,
    /// "rule": one of the AI rules; "mcp": an AI program through the MCP server.
    pub by: String,
    /// The rule's id, or the program's name.
    pub who: String,
    /// The rule's name at the time (it may be renamed or gone since).
    pub who_name: String,
    /// The AI connection that answered, for a rule.
    pub ai: String,
    pub account_id: String,
    /// Where the letter was when it was done.
    pub folder: String,
    pub from: String,
    pub subject: String,
    /// The AI's answer to the rule's question.
    pub answer: String,
    /// What was done: "read", "unread", "flag", "unflag", "label:<id>",
    /// "unlabel:<id>", "move:<path>", "trash:<path>", "deleted", "notify",
    /// "channel:<id>", "draft", "send", "save".
    pub actions: Vec<String>,
    pub error: Option<String>,
    pub undone: bool,
}

/// What the journal list asks for.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LogQuery {
    pub search: String,
    /// One rule's id or one program's name.
    pub who: String,
    pub errors: bool,
    /// Older than this (Unix ms), for the next page.
    pub before: Option<i64>,
    pub limit: u32,
}

const LOG_COLS: &str = "id, at, by, who, who_name, ai, account_id, folder, from_, subject, answer, actions_json, error, undone";

fn log_row(r: &Row) -> rusqlite::Result<LogEntry> {
    let actions: String = r.get(11)?;
    Ok(LogEntry {
        id: r.get(0)?,
        at: r.get(1)?,
        by: r.get(2)?,
        who: r.get(3)?,
        who_name: r.get(4)?,
        ai: r.get(5)?,
        account_id: r.get(6)?,
        folder: r.get(7)?,
        from: r.get(8)?,
        subject: r.get(9)?,
        answer: r.get(10)?,
        actions: serde_json::from_str(&actions).unwrap_or_default(),
        error: r.get(12)?,
        undone: r.get::<_, i64>(13)? != 0,
    })
}

/// How long the AI journal keeps a line.
pub const LOG_KEEP_MS: i64 = 90 * 86_400_000;

fn like_pattern(s: &str) -> String {
    let escaped = s
        .trim()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// The database and the files SQLite keeps beside it; the database itself last,
/// so a move cut short is finished next time.
fn db_files(db: &Path) -> [PathBuf; 3] {
    let with = |ext: &str| {
        let mut s = db.as_os_str().to_owned();
        s.push(ext);
        PathBuf::from(s)
    };
    [with("-wal"), with("-shm"), db.to_path_buf()]
}

/// Move a closed database (with its -wal/-shm) to `to`, on another drive too.
pub fn move_db(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    for (a, b) in db_files(from).iter().zip(db_files(to).iter()) {
        if !a.exists() || std::fs::rename(a, b).is_ok() {
            continue;
        }
        // Under a temporary name first: a copy cut short is never taken for the database.
        let mut part = b.as_os_str().to_owned();
        part.push(".part");
        let part = PathBuf::from(part);
        std::fs::copy(a, &part)
            .and_then(|_| std::fs::rename(&part, b))
            .map_err(|e| anyhow!("copy {} to {}: {e}", a.display(), b.display()))?;
        let _ = std::fs::remove_file(a);
    }
    Ok(())
}

fn open_conn(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let conn = Connection::open(path)?;
    // auto_vacuum takes effect in a new file only (older ones switch in `compact`):
    // space of deleted mail can then go back to the disk.
    conn.execute_batch(
        "PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;          PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;",
    )?;
    conn.execute_batch(SCHEMA)?;
    // The full-text index came later: the mail cached before it is indexed
    // in the background (`fts_catch_up`), up to the newest message of now.
    let has_fts: bool = conn
        .prepare("SELECT 1 FROM sqlite_master WHERE name = 'msg_fts'")?
        .exists([])?;
    conn.execute_batch(FTS_SCHEMA)?;
    if !has_fts {
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('fts_upto', (SELECT COALESCE(MAX(id), 0) FROM messages))",
            [],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('fts_done', 0)",
            [],
        )?;
    }
    Ok(conn)
}

/// The file is not a database or is damaged (half-synced, disk error).
fn is_broken(e: &anyhow::Error) -> bool {
    matches!(
        e.downcast_ref::<rusqlite::Error>()
            .and_then(|e| e.sqlite_error_code()),
        Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)
    )
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self(Mutex::new(open_conn(path)?)))
    }

    /// Open, or when the file is damaged set it aside as `*.broken` and start an
    /// empty cache: mail is downloaded again from the servers.
    pub fn open_or_reset(path: &Path) -> Result<Self> {
        match Self::open(path) {
            Err(e) if is_broken(&e) => {
                let mut aside = path.as_os_str().to_owned();
                aside.push(".broken");
                // Only the latest damaged copy is kept.
                for f in db_files(Path::new(&aside)) {
                    let _ = std::fs::remove_file(f);
                }
                move_db(path, Path::new(&aside))?;
                Self::open(path)
            }
            r => r,
        }
    }

    /// The database file in use.
    pub fn file(&self) -> PathBuf {
        self.conn().path().map(PathBuf::from).unwrap_or_default()
    }

    /// Fold the write-ahead log into the database file, so a copy of the file
    /// alone (a synced folder, a backup) is whole.
    pub fn checkpoint(&self) {
        let _ = self
            .conn()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    /// Use the database at `to` from now on. With `carry` the current one moves
    /// there first (unless `to` already has one). On failure nothing changes.
    pub fn relocate(&self, to: &Path, carry: bool) -> Result<()> {
        let mut conn = self.conn();
        let from = conn
            .path()
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("the mail cache has no file"))?;
        if crate::store::same_dir(&from, to) {
            return Ok(());
        }
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        // Close the file while it moves; nobody else can use the cache meanwhile.
        drop(std::mem::replace(&mut *conn, Connection::open_in_memory()?));
        let moved = carry && !to.exists();
        let result = (if moved { move_db(&from, to) } else { Ok(()) }).and_then(|()| open_conn(to));
        match result {
            Ok(c) => {
                *conn = c;
                Ok(())
            }
            Err(e) => {
                if moved && !from.exists() {
                    let _ = move_db(to, &from);
                }
                *conn = open_conn(&from)?;
                Err(e)
            }
        }
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- folders ---------------------------------------------------------

    /// Replace the folder list of an account, keeping sync state of folders
    /// that still exist and dropping cached messages of removed folders.
    pub fn replace_folders(&self, account_id: &str, folders: &[FolderRow]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let existing: Vec<String> = {
            let mut st = tx.prepare("SELECT path FROM folders WHERE account_id = ?1")?;
            let rows = st.query_map([account_id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for path in existing
            .iter()
            .filter(|p| !folders.iter().any(|f| &f.path == *p))
        {
            tx.execute(
                "DELETE FROM messages WHERE account_id = ?1 AND folder = ?2",
                params![account_id, path],
            )?;
            tx.execute(
                "DELETE FROM folders WHERE account_id = ?1 AND path = ?2",
                params![account_id, path],
            )?;
        }
        for f in folders {
            tx.execute(
                "INSERT INTO folders (account_id, path, name, role, selectable, depth, sort, unseen, total)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, COALESCE(?8, 0), COALESCE(?9, 0))
                 ON CONFLICT (account_id, path) DO UPDATE SET
                   name = excluded.name, role = excluded.role, selectable = excluded.selectable,
                   depth = excluded.depth, sort = excluded.sort,
                   unseen = COALESCE(?8, folders.unseen), total = COALESCE(?9, folders.total)",
                params![account_id, f.path, f.name, f.role, f.selectable, f.depth, f.sort, f.unseen, f.total],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn folders(&self) -> Result<Vec<Folder>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT account_id, path, name, role, selectable, unseen, total, depth FROM folders ORDER BY account_id, sort",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Folder {
                account_id: r.get(0)?,
                path: r.get(1)?,
                name: r.get(2)?,
                role: r.get(3)?,
                selectable: r.get(4)?,
                unseen: r.get(5)?,
                total: r.get(6)?,
                depth: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn folder_by_role(&self, account_id: &str, role: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT path FROM folders WHERE account_id = ?1 AND role = ?2 AND selectable = 1 ORDER BY sort LIMIT 1",
                params![account_id, role],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn folder_role(&self, account_id: &str, path: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT role FROM folders WHERE account_id = ?1 AND path = ?2",
                params![account_id, path],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn uidvalidity(&self, account_id: &str, path: &str) -> Result<Option<u32>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT uidvalidity FROM folders WHERE account_id = ?1 AND path = ?2",
                params![account_id, path],
                |r| r.get::<_, Option<u32>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn set_folder_state(
        &self,
        account_id: &str,
        path: &str,
        uidvalidity: Option<u32>,
        total: u32,
        unseen: u32,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE folders SET uidvalidity = ?3, total = ?4, unseen = ?5 WHERE account_id = ?1 AND path = ?2",
            params![account_id, path, uidvalidity, total, unseen],
        )?;
        Ok(())
    }

    pub fn adjust_unseen(&self, account_id: &str, path: &str, delta: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE folders SET unseen = MAX(0, unseen + ?3) WHERE account_id = ?1 AND path = ?2",
            params![account_id, path, delta],
        )?;
        Ok(())
    }

    pub fn clear_folder(&self, account_id: &str, path: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM messages WHERE account_id = ?1 AND folder = ?2",
            params![account_id, path],
        )?;
        Ok(())
    }

    /// Everything in the folder was marked read.
    pub fn folder_all_seen(&self, account_id: &str, path: &str) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "UPDATE messages SET seen = 1 WHERE account_id = ?1 AND folder = ?2 AND seen = 0",
            params![account_id, path],
        )?;
        conn.execute(
            "UPDATE folders SET unseen = 0 WHERE account_id = ?1 AND path = ?2",
            params![account_id, path],
        )?;
        Ok(())
    }

    /// The folder was emptied on the server.
    pub fn folder_emptied(&self, account_id: &str, path: &str) -> Result<()> {
        self.clear_folder(account_id, path)?;
        self.conn().execute(
            "UPDATE folders SET unseen = 0, total = 0 WHERE account_id = ?1 AND path = ?2",
            params![account_id, path],
        )?;
        Ok(())
    }

    /// Accounts this cache holds anything of.
    pub fn account_ids(&self) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT account_id FROM folders UNION SELECT account_id FROM messages UNION SELECT account_id FROM outbox",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_account(&self, account_id: &str) -> Result<()> {
        let conn = self.conn();
        conn.execute("DELETE FROM messages WHERE account_id = ?1", [account_id])?;
        conn.execute("DELETE FROM folders WHERE account_id = ?1", [account_id])?;
        conn.execute("DELETE FROM outbox WHERE account_id = ?1", [account_id])?;
        conn.execute("DELETE FROM drafts WHERE account_id = ?1", [account_id])?;
        conn.execute("DELETE FROM labels WHERE account_id = ?1", [account_id])?;
        // Its letters' chats and its own.
        conn.execute("DELETE FROM ai_threads WHERE account_id = ?1", [account_id])?;
        Ok(())
    }

    /// Forget an account's downloaded mail and folders, so it is fetched
    /// afresh. Its unsent mail ("Outbox") stays.
    pub fn clear_account_cache(&self, account_id: &str) -> Result<()> {
        let conn = self.conn();
        conn.execute("DELETE FROM messages WHERE account_id = ?1", [account_id])?;
        conn.execute("DELETE FROM folders WHERE account_id = ?1", [account_id])?;
        Ok(())
    }

    /// Roughly how much of the file an account's mail takes: its text in the
    /// rows and index entries, opened bodies and unsent mail.
    pub fn account_size(&self, account_id: &str) -> Result<(i64, i64)> {
        let conn = self.conn();
        let bytes = |col: &str| format!("COALESCE(LENGTH(CAST({col} AS BLOB)), 0)");
        let row = [
            "subject",
            "from_name",
            "from_addr",
            "to_json",
            "cc_json",
            "preview",
            "message_id",
            "in_reply_to",
            "refs",
        ]
        .map(bytes)
        .join(" + ");
        let body = ["b.html", "b.text", "b.attachments_json", "b.reply_to_json"]
            .map(bytes)
            .join(" + ");
        conn.query_row(
            &format!(
                "SELECT
                   (SELECT COALESCE(SUM({row} + 3 * (LENGTH(account_id) + LENGTH(folder)) + 80), 0)
                      FROM messages WHERE account_id = ?1)
                 + (SELECT COALESCE(SUM({body} + 16), 0)
                      FROM bodies b JOIN messages m ON m.id = b.msg_id WHERE m.account_id = ?1)
                 + (SELECT COALESCE(SUM(LENGTH(raw) + 200), 0) FROM outbox WHERE account_id = ?1),
                   (SELECT COUNT(*) FROM messages WHERE account_id = ?1)"
            ),
            [account_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(Into::into)
    }

    /// Bytes the cache takes on disk, its write-ahead log included.
    pub fn disk_size(&self) -> u64 {
        let file = self.file();
        db_files(&file)
            .iter()
            .filter_map(|f| std::fs::metadata(f).ok())
            .map(|m| m.len())
            .sum()
    }

    /// Give the room of deleted mail back to the disk. The first time in an
    /// older file this rewrites it whole (VACUUM), switching it to freeing
    /// room as it goes; later it is quick.
    pub fn compact(&self) -> Result<()> {
        let conn = self.conn();
        let mode: i64 = conn.query_row("PRAGMA auto_vacuum", [], |r| r.get(0))?;
        if mode == 2 {
            // Each step frees one page: run it to the end.
            let mut st = conn.prepare("PRAGMA incremental_vacuum")?;
            let mut rows = st.query([])?;
            while rows.next()?.is_some() {}
        } else {
            conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;")?;
        }
        // The file itself shrinks when the log is folded back in.
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    // ---- outbox ----------------------------------------------------------

    pub fn outbox_add(&self, q: &Queued, error: &str) -> Result<i64> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO outbox (account_id, created, subject, to_text, env_from, env_to_json, raw, replied_src, attempts, error) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
            params![
                q.account_id,
                chrono::Utc::now().timestamp_millis(),
                q.subject,
                q.to_text,
                q.env_from,
                serde_json::to_string(&q.env_to)?,
                q.raw,
                q.replied_src,
                error,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn outbox_list(&self) -> Result<Vec<OutboxItem>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT id, account_id, subject, to_text, created, attempts, error, failed FROM outbox ORDER BY created DESC",
        )?;
        let rows = st.query_map([], |r| {
            Ok(OutboxItem {
                id: r.get(0)?,
                account_id: r.get(1)?,
                subject: r.get(2)?,
                to: r.get(3)?,
                created: r.get(4)?,
                attempts: r.get(5)?,
                error: r.get(6)?,
                failed: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Messages the retry loop should try again, oldest first.
    pub fn outbox_due(&self) -> Result<Vec<i64>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT id FROM outbox WHERE failed = 0 ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn outbox_get(&self, id: i64) -> Result<Option<Queued>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT account_id, subject, to_text, env_from, env_to_json, raw, replied_src FROM outbox WHERE id = ?1",
                [id],
                |r| {
                    Ok(Queued {
                        account_id: r.get(0)?,
                        subject: r.get(1)?,
                        to_text: r.get(2)?,
                        env_from: r.get(3)?,
                        env_to: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                        raw: r.get(5)?,
                        replied_src: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn outbox_delete(&self, id: i64) -> Result<()> {
        self.conn()
            .execute("DELETE FROM outbox WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Record a failed try; `failed` stops automatic retries.
    pub fn outbox_failed(&self, id: i64, error: &str, failed: bool) -> Result<()> {
        self.conn().execute(
            "UPDATE outbox SET attempts = attempts + 1, error = ?2, failed = ?3 WHERE id = ?1",
            params![id, error, failed],
        )?;
        Ok(())
    }

    // ---- messages: sync --------------------------------------------------

    pub fn uid_bounds(&self, account_id: &str, path: &str) -> Result<Option<(u32, u32)>> {
        Ok(self.conn().query_row(
            "SELECT MIN(uid), MAX(uid) FROM messages WHERE account_id = ?1 AND folder = ?2 AND extra = 0",
            params![account_id, path],
            |r| Ok(r.get::<_, Option<u32>>(0)?.zip(r.get::<_, Option<u32>>(1)?)),
        )?)
    }

    pub fn cached_uids(
        &self,
        account_id: &str,
        path: &str,
    ) -> Result<Vec<(u32, bool, bool, bool)>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT uid, seen, flagged, answered FROM messages WHERE account_id = ?1 AND folder = ?2",
        )?;
        let rows = st.query_map(params![account_id, path], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn insert_messages(&self, account_id: &str, path: &str, msgs: &[NewMessage]) -> Result<()> {
        self.insert_with(account_id, path, msgs, false)
    }

    /// Messages a server search found: kept apart from the synced window.
    pub fn insert_found(&self, account_id: &str, path: &str, msgs: &[NewMessage]) -> Result<()> {
        self.insert_with(account_id, path, msgs, true)
    }

    fn insert_with(
        &self,
        account_id: &str,
        path: &str,
        msgs: &[NewMessage],
        extra: bool,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut st = tx.prepare(
                "INSERT INTO messages (account_id, folder, uid, message_id, in_reply_to, refs, subject,
                   from_name, from_addr, to_json, cc_json, date, seen, flagged, answered, has_attachments, preview, size, extra)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                 ON CONFLICT (account_id, folder, uid) DO UPDATE SET extra = 0 WHERE extra = 1 AND excluded.extra = 0",
            )?;
            for m in msgs {
                st.execute(params![
                    account_id,
                    path,
                    m.uid,
                    m.message_id,
                    m.in_reply_to,
                    m.references,
                    m.subject,
                    m.from.name,
                    m.from.address,
                    serde_json::to_string(&m.to)?,
                    serde_json::to_string(&m.cc)?,
                    m.date,
                    m.seen,
                    m.flagged,
                    m.answered,
                    m.has_attachments,
                    m.preview,
                    m.size,
                    extra,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The cached messages with these UIDs in a folder.
    pub fn by_uids(
        &self,
        account_id: &str,
        path: &str,
        uids: &[u32],
    ) -> Result<Vec<MessageSummary>> {
        if uids.is_empty() {
            return Ok(vec![]);
        }
        let conn = self.conn();
        let list = uids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut st = conn.prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM messages m WHERE m.account_id = ?1 AND m.folder = ?2 AND m.uid IN ({list})"
        ))?;
        let rows = st.query_map(params![account_id, path], summary_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The same messages, each replaced by its copy in a real folder when it is only
    /// found in a copy folder (Gmail's "All Mail"), without repeats, newest first.
    pub fn prefer_copies(&self, found: Vec<MessageSummary>) -> Result<Vec<MessageSummary>> {
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder \
             WHERE m.account_id = ?1 AND m.message_id = (SELECT message_id FROM messages WHERE id = ?2) AND m.message_id != '' \
             AND COALESCE(f.role, '') NOT IN {DUP_ROLES} ORDER BY CASE f.role WHEN 'inbox' THEN 0 ELSE 1 END LIMIT 1"
        ))?;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for m in found {
            let better = st
                .query_row(params![m.account_id, m.id], summary_from_row)
                .optional()?;
            let m = better.unwrap_or(m);
            if seen.insert(m.id) {
                out.push(m);
            }
        }
        out.sort_by_key(|m| std::cmp::Reverse(m.date));
        Ok(out)
    }

    /// Those of these messages that are still cached.
    pub fn summaries(&self, ids: &[i64]) -> Result<Vec<MessageSummary>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let conn = self.conn();
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let mut st = conn.prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM messages m WHERE m.id IN ({list}) ORDER BY m.date DESC"
        ))?;
        let rows = st.query_map([], summary_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The cached message with this Message-ID in the account, if any (for the
    /// original of a reply draft).
    pub fn by_message_id(&self, account_id: &str, message_id: &str) -> Result<Option<i64>> {
        let id = message_id.trim().trim_matches(|c| c == '<' || c == '>');
        if id.is_empty() {
            return Ok(None);
        }
        Ok(self
            .conn()
            .query_row(
                "SELECT id FROM messages WHERE account_id = ?1 AND (message_id = ?2 OR message_id = ?3) LIMIT 1",
                params![account_id, id, format!("<{id}>")],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// UIDs of the cached messages in a folder with this Message-ID.
    pub fn uids_with_message_id(
        &self,
        account_id: &str,
        path: &str,
        message_id: &str,
    ) -> Result<Vec<u32>> {
        let id = message_id.trim().trim_matches(|c| c == '<' || c == '>');
        if id.is_empty() {
            return Ok(vec![]);
        }
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT uid FROM messages WHERE account_id = ?1 AND folder = ?2 AND (message_id = ?3 OR message_id = ?4)",
        )?;
        let rows = st.query_map(params![account_id, path, id, format!("<{id}>")], |r| {
            r.get(0)
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- drafts that wait for the server --------------------------------

    pub fn draft_put(
        &self,
        draft_id: &str,
        account_id: &str,
        json: &str,
        error: Option<&str>,
    ) -> Result<()> {
        self.conn().execute(
            "INSERT INTO drafts (draft_id, account_id, json, updated, error) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT (draft_id) DO UPDATE SET account_id = ?2, json = ?3, updated = ?4, error = ?5",
            params![draft_id, account_id, json, chrono::Utc::now().timestamp_millis(), error],
        )?;
        Ok(())
    }

    pub fn draft_delete(&self, draft_id: &str) -> Result<()> {
        self.conn()
            .execute("DELETE FROM drafts WHERE draft_id = ?1", [draft_id])?;
        Ok(())
    }

    /// (draft id, json, when, last error) of every draft not yet on the server.
    pub fn drafts_waiting(&self) -> Result<Vec<WaitingRow>> {
        let conn = self.conn();
        let mut st =
            conn.prepare("SELECT draft_id, json, updated, error FROM drafts ORDER BY updated")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// (json, version) of a draft that waits.
    pub fn draft_get(&self, draft_id: &str) -> Result<Option<(String, i64)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT json, updated FROM drafts WHERE draft_id = ?1",
                [draft_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// This version is on the server: it no longer waits (a newer one still does).
    pub fn draft_done(&self, draft_id: &str, updated: i64) -> Result<()> {
        self.conn().execute(
            "DELETE FROM drafts WHERE draft_id = ?1 AND updated = ?2",
            params![draft_id, updated],
        )?;
        Ok(())
    }

    pub fn draft_failed(&self, draft_id: &str, error: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE drafts SET error = ?2 WHERE draft_id = ?1",
            params![draft_id, error],
        )?;
        Ok(())
    }

    /// Apply server flags; returns true when something changed.
    pub fn update_flags(
        &self,
        account_id: &str,
        path: &str,
        flags: &[(u32, bool, bool, bool)],
    ) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut changed = 0;
        {
            let mut st = tx.prepare(
                "UPDATE messages SET seen = ?4, flagged = ?5, answered = ?6
                 WHERE account_id = ?1 AND folder = ?2 AND uid = ?3
                   AND (seen != ?4 OR flagged != ?5 OR answered != ?6)",
            )?;
            for (uid, seen, flagged, answered) in flags {
                changed += st.execute(params![account_id, path, uid, seen, flagged, answered])?;
            }
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn delete_uids(&self, account_id: &str, path: &str, uids: &[u32]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut st = tx.prepare(
                "DELETE FROM messages WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
            )?;
            for uid in uids {
                st.execute(params![account_id, path, uid])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_ids(&self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let ph = vec!["?"; ids.len()].join(",");
        self.conn().execute(
            &format!("DELETE FROM messages WHERE id IN ({ph})"),
            params_from_iter(ids),
        )?;
        Ok(())
    }

    pub fn set_has_attachments(&self, id: i64, value: bool) -> Result<()> {
        self.conn().execute(
            "UPDATE messages SET has_attachments = ?2 WHERE id = ?1",
            params![id, value],
        )?;
        Ok(())
    }

    // ---- messages: queries -----------------------------------------------

    pub fn list(&self, req: &ListRequest) -> Result<Vec<MessageSummary>> {
        let mut sql = format!(
            "SELECT {SUMMARY_COLS} FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder WHERE "
        );
        let mut args: Vec<String> = Vec::new();
        let search = req.search.trim();
        if !search.is_empty() {
            // Search spans every cached folder.
            sql.push_str(&format!("COALESCE(f.role, '') NOT IN {DUP_ROLES}"));
        } else {
            match &req.view {
                View::AllInbox => sql.push_str("f.role = 'inbox'"),
                View::Unread => sql.push_str(&format!(
                    "m.seen = 0 AND COALESCE(f.role, '') NOT IN {DUP_ROLES} AND COALESCE(f.role, '') NOT IN ('trash','junk','sent','drafts')"
                )),
                View::Flagged => sql.push_str(&format!(
                    "m.flagged = 1 AND COALESCE(f.role, '') NOT IN {DUP_ROLES} AND COALESCE(f.role, '') != 'trash'"
                )),
                View::Junk => sql.push_str("f.role = 'junk'"),
                View::Outbox => sql.push_str("1 = 0"),
                View::Folder { account_id, path } => {
                    sql.push_str("m.account_id = ? AND m.folder = ?");
                    args.push(account_id.clone());
                    args.push(path.clone());
                }
                View::Label { id } => {
                    sql.push_str(&format!(
                        "COALESCE(f.role, '') NOT IN {DUP_ROLES} AND COALESCE(f.role, '') != 'trash' AND EXISTS \
                         (SELECT 1 FROM labels l WHERE l.label = ? AND l.account_id = m.account_id AND l.msg_key = {MSG_KEY})"
                    ));
                    args.push(id.clone());
                }
            }
        }
        if !search.is_empty() {
            match fts_query(search) {
                Some(q) => {
                    sql.push_str(" AND m.id IN (SELECT rowid FROM msg_fts WHERE msg_fts MATCH ?)");
                    args.push(q);
                }
                // Only punctuation: look for it as it is.
                None => {
                    sql.push_str(
                        " AND (m.subject LIKE ? ESCAPE '\\' OR m.from_addr LIKE ? ESCAPE '\\' OR m.preview LIKE ? ESCAPE '\\')",
                    );
                    let p = like_pattern(search);
                    for _ in 0..3 {
                        args.push(p.clone());
                    }
                }
            }
        }
        sql.push_str(&format!(
            " ORDER BY m.date DESC LIMIT {}",
            req.limit.clamp(1, 5000)
        ));
        let conn = self.conn();
        let mut st = conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args.iter()), summary_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Messages matching an AI program's search, newest first. Every word must
    /// appear in the subject, a sender or recipient, or the preview.
    pub fn find(&self, q: &Find) -> Result<Vec<MessageSummary>> {
        if q.accounts.is_empty() {
            return Ok(vec![]);
        }
        let mut sql = format!(
            "SELECT {SUMMARY_COLS} FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder \
             WHERE m.account_id IN ({})",
            vec!["?"; q.accounts.len()].join(",")
        );
        let mut args: Vec<rusqlite::types::Value> =
            q.accounts.iter().map(|a| a.clone().into()).collect();
        let found = q
            .found
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        if q.folders.is_empty() {
            // Copies (Gmail's "All Mail"…), Trash and Spam only when asked for.
            let copies = if found.is_empty() {
                format!("COALESCE(f.role, '') NOT IN {DUP_ROLES}")
            } else {
                format!("(COALESCE(f.role, '') NOT IN {DUP_ROLES} OR m.id IN ({found}))")
            };
            sql.push_str(&format!(
                " AND {copies} AND COALESCE(f.role, '') NOT IN ('trash','junk')"
            ));
        } else {
            let one = vec!["(m.account_id = ? AND m.folder = ?)"; q.folders.len()].join(" OR ");
            sql.push_str(&format!(" AND ({one})"));
            for (a, p) in &q.folders {
                args.push(a.clone().into());
                args.push(p.clone().into());
            }
        }
        if let Some(fq) = fts_query(&q.words.join(" ")) {
            let fq = if q.any {
                fq.replace("* \"", "* OR \"")
            } else {
                fq
            };
            args.push(fq.into());
            let all = "m.id IN (SELECT rowid FROM msg_fts WHERE msg_fts MATCH ?)";
            if found.is_empty() {
                sql.push_str(&format!(" AND {all}"));
            } else {
                sql.push_str(&format!(" AND (({all}) OR m.id IN ({found}))"));
            }
        }
        if let Some(from) = q.from.as_deref().filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND (m.from_name LIKE ? ESCAPE '\\' OR m.from_addr LIKE ? ESCAPE '\\')");
            args.push(like_pattern(from).into());
            args.push(like_pattern(from).into());
        }
        if let Some(to) = q.to.as_deref().filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND (m.to_json LIKE ? ESCAPE '\\' OR m.cc_json LIKE ? ESCAPE '\\')");
            args.push(like_pattern(to).into());
            args.push(like_pattern(to).into());
        }
        if let Some(t) = q.since {
            sql.push_str(" AND m.date >= ?");
            args.push(t.into());
        }
        if let Some(t) = q.before {
            sql.push_str(" AND m.date < ?");
            args.push(t.into());
        }
        for (col, v) in [
            ("m.seen", q.unread.map(|u| !u)),
            ("m.flagged", q.flagged),
            ("m.has_attachments", q.attachments),
        ] {
            if let Some(v) = v {
                sql.push_str(&format!(" AND {col} = ?"));
                args.push((v as i64).into());
            }
        }
        if let Some(l) = &q.label {
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM labels l WHERE l.account_id = m.account_id AND l.msg_key = {MSG_KEY} AND l.label = ?)"
            ));
            args.push(l.clone().into());
        }
        sql.push_str(" ORDER BY m.date DESC LIMIT ? OFFSET ?");
        args.push(i64::from(q.limit).into());
        args.push(i64::from(q.offset).into());
        let conn = self.conn();
        let mut st = conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args.iter()), summary_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn summary(&self, id: i64) -> Result<Option<MessageSummary>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {SUMMARY_COLS} FROM messages m WHERE m.id = ?1"),
                [id],
                summary_from_row,
            )
            .optional()?)
    }

    pub fn headers(&self, id: i64) -> Result<Option<(Headers, Vec<Addr>)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT message_id, in_reply_to, refs, cc_json FROM messages WHERE id = ?1",
                [id],
                |r| {
                    let cc: String = r.get(3)?;
                    Ok((
                        Headers {
                            message_id: r.get(0)?,
                            in_reply_to: r.get(1)?,
                            references: r.get(2)?,
                        },
                        serde_json::from_str(&cc).unwrap_or_default(),
                    ))
                },
            )
            .optional()?)
    }

    pub fn locate(&self, ids: &[i64]) -> Result<Vec<Location>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let ph = vec!["?"; ids.len()].join(",");
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT id, account_id, folder, uid, seen FROM messages WHERE id IN ({ph})"
        ))?;
        let rows = st.query_map(params_from_iter(ids), |r| {
            Ok(Location {
                id: r.get(0)?,
                account_id: r.get(1)?,
                folder: r.get(2)?,
                uid: r.get(3)?,
                seen: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_flag(&self, ids: &[i64], column: &str, value: bool) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let col = match column {
            "seen" | "flagged" | "answered" => column,
            _ => anyhow::bail!("bad column"),
        };
        let ph = vec!["?"; ids.len()].join(",");
        let mut args: Vec<i64> = vec![value as i64];
        args.extend_from_slice(ids);
        self.conn().execute(
            &format!("UPDATE messages SET {col} = ? WHERE id IN ({ph})"),
            params_from_iter(args),
        )?;
        Ok(())
    }

    /// Mail from or to `address`; only in one mailbox when `account_id` is given.
    pub fn history(
        &self,
        address: &str,
        account_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<MessageSummary>> {
        let conn = self.conn();
        // The same message can sit in several folders (sent to yourself, or between
        // two of your accounts): keep one copy per Message-ID, preferring the received one.
        // Deleted and spam letters are not the correspondence: a letter deleted from this
        // list would otherwise stay in it, moved to the trash.
        let mut st = conn.prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM (
               SELECT m.*, ROW_NUMBER() OVER (
                   PARTITION BY COALESCE(NULLIF(m.message_id, ''), 'id' || m.id)
                   ORDER BY COALESCE(f.role = 'sent', 0), m.id
                 ) AS rn
               FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder
               WHERE COALESCE(f.role, '') NOT IN {DUP_ROLES}
                 AND COALESCE(f.role, '') NOT IN ('trash', 'junk')
                 AND (m.from_addr = ?1 COLLATE NOCASE OR m.to_json LIKE ?2 ESCAPE '\\')
                 AND (?4 IS NULL OR m.account_id = ?4)
             ) m
             WHERE m.rn = 1
             ORDER BY m.date DESC LIMIT ?3"
        ))?;
        let pattern = like_pattern(&format!("\"{}\"", address));
        let rows = st.query_map(
            params![address, pattern, limit, account_id],
            summary_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn contacts(&self, query: &str, limit: u32) -> Result<Vec<Contact>> {
        let conn = self.conn();
        let p = like_pattern(query);
        let mut st = conn.prepare(
            "SELECT name, address, COUNT(*) AS n FROM (
               SELECT from_name AS name, from_addr AS address FROM messages
               UNION ALL
               SELECT json_extract(j.value, '$.name'), json_extract(j.value, '$.address')
                 FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder, json_each(m.to_json) j
                 WHERE f.role = 'sent'
             )
             WHERE address != '' AND (address LIKE ?1 ESCAPE '\\' OR name LIKE ?1 ESCAPE '\\')
             GROUP BY lower(address) ORDER BY n DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![p, limit], |r| {
            Ok(Contact {
                name: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                address: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// People in these mailboxes (and only these folders, if given): name,
    /// address, messages, the newest one's date. The most frequent first.
    pub fn correspondents(
        &self,
        query: &str,
        accounts: &[String],
        folders: Option<&[(String, String)]>,
        limit: u32,
    ) -> Result<Vec<(String, String, i64, i64)>> {
        if accounts.is_empty() || folders.is_some_and(|f| f.is_empty()) {
            return Ok(vec![]);
        }
        let mut once: Vec<rusqlite::types::Value> = Vec::new();
        let mut place = format!("m.account_id IN ({})", vec!["?"; accounts.len()].join(","));
        once.extend(accounts.iter().map(|a| a.clone().into()));
        if let Some(f) = folders {
            place.push_str(&format!(
                " AND ({})",
                vec!["(m.account_id = ? AND m.folder = ?)"; f.len()].join(" OR ")
            ));
            for (a, p) in f {
                once.push(a.clone().into());
                once.push(p.clone().into());
            }
        }
        // The place comes twice (senders, and those written to), then the words.
        let mut args = once.clone();
        args.extend(once);
        args.push(like_pattern(query).into());
        args.push(like_pattern(query).into());
        args.push(i64::from(limit).into());
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT MAX(name), address, COUNT(*) AS n, MAX(date) FROM (
               SELECT m.from_name AS name, m.from_addr AS address, m.date AS date
                 FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder
                 WHERE COALESCE(f.role, '') NOT IN {DUP_ROLES} AND {place}
               UNION ALL
               SELECT json_extract(j.value, '$.name'), json_extract(j.value, '$.address'), m.date
                 FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder, json_each(m.to_json) j
                 WHERE f.role = 'sent' AND {place}
             )
             WHERE address != '' AND (address LIKE ? ESCAPE '\\' OR name LIKE ? ESCAPE '\\')
             GROUP BY lower(address) ORDER BY n DESC, MAX(date) DESC LIMIT ?"
        ))?;
        let rows = st.query_map(params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Size on the server, in bytes.
    pub fn size(&self, id: i64) -> Result<i64> {
        Ok(self
            .conn()
            .query_row("SELECT size FROM messages WHERE id = ?1", [id], |r| {
                r.get(0)
            })?)
    }

    /// Every cached inbox message with its sender: (id, account, address).
    pub fn inbox_senders(&self) -> Result<Vec<(i64, String, String)>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT m.id, m.account_id, m.from_addr FROM messages m
             JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder
             WHERE f.role = 'inbox'",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn total_inbox_unseen(&self) -> Result<u32> {
        Ok(self.conn().query_row(
            "SELECT COALESCE(SUM(unseen), 0) FROM folders WHERE role = 'inbox'",
            [],
            |r| r.get(0),
        )?)
    }

    // ---- bodies ----------------------------------------------------------

    pub fn body(&self, id: i64) -> Result<Option<Body>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT b.html, b.text, b.attachments_json, m.cc_json, b.reply_to_json, b.has_remote, b.invite, b.pgp
                 FROM bodies b JOIN messages m ON m.id = b.msg_id WHERE b.msg_id = ?1",
                [id],
                |r| {
                    let att: String = r.get(2)?;
                    let cc: String = r.get(3)?;
                    let rt: String = r.get(4)?;
                    Ok(Body {
                        html: r.get(0)?,
                        text: r.get(1)?,
                        attachments: serde_json::from_str(&att).unwrap_or_default(),
                        cc: serde_json::from_str(&cc).unwrap_or_default(),
                        reply_to: serde_json::from_str(&rt).unwrap_or_default(),
                        has_remote: r.get(5)?,
                        invite: r.get(6)?,
                        pgp: r.get(7)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn save_body(&self, id: i64, body: &Body) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT OR REPLACE INTO bodies (msg_id, html, text, attachments_json, reply_to_json, has_remote, invite, pgp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                body.html,
                body.text,
                serde_json::to_string(&body.attachments)?,
                serde_json::to_string(&body.reply_to)?,
                body.has_remote,
                body.invite,
                body.pgp
            ],
        )?;
        conn.execute(
            "UPDATE messages SET cc_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&body.cc)?],
        )?;
        conn.execute(
            &format!(
                "INSERT OR REPLACE INTO msg_fts (rowid, subject, people, body)
                 SELECT m.id, m.subject, {FTS_PEOPLE}, ?2 FROM messages m WHERE m.id = ?1"
            ),
            params![id, fts_text(body)],
        )?;
        Ok(())
    }

    // ---- labels ----------------------------------------------------------

    /// Put a label on these messages, or take it off.
    pub fn set_label(&self, ids: &[i64], label: &str, on: bool) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let conn = self.conn();
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        if on {
            conn.execute(
                &format!(
                    "INSERT OR IGNORE INTO labels (account_id, msg_key, label)
                     SELECT m.account_id, {MSG_KEY}, ?1 FROM messages m WHERE m.id IN ({list})"
                ),
                [label],
            )?;
        } else {
            conn.execute(
                &format!(
                    "DELETE FROM labels WHERE label = ?1 AND (account_id, msg_key) IN
                     (SELECT m.account_id, {MSG_KEY} FROM messages m WHERE m.id IN ({list}))"
                ),
                [label],
            )?;
        }
        Ok(())
    }

    /// A label is gone from the settings: off every message.
    pub fn drop_label(&self, label: &str) -> Result<()> {
        self.conn()
            .execute("DELETE FROM labels WHERE label = ?1", [label])?;
        Ok(())
    }

    /// Messages carrying each label (copies counted once), for the sidebar.
    pub fn label_counts(&self) -> Result<Vec<(String, i64, i64)>> {
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT l.label, COUNT(DISTINCT m.account_id || {MSG_KEY}), \
               COUNT(DISTINCT CASE WHEN m.seen = 0 THEN m.account_id || {MSG_KEY} END)
             FROM labels l
             JOIN messages m ON m.account_id = l.account_id AND l.msg_key = {MSG_KEY}
             JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder
             WHERE COALESCE(f.role, '') NOT IN {DUP_ROLES} AND COALESCE(f.role, '') != 'trash'
             GROUP BY l.label"
        ))?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- AI notes --------------------------------------------------------

    pub fn note_add(
        &self,
        kind: &str,
        digest_id: &str,
        title: &str,
        text: &str,
        refs: &[i64],
    ) -> Result<Note> {
        let conn = self.conn();
        let created = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO ai_notes (kind, digest_id, created, title, text, refs_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![kind, digest_id, created, title, text, serde_json::to_string(refs)?],
        )?;
        let id = conn.last_insert_rowid();
        // Only the latest few of each summary are kept.
        conn.execute(
            "DELETE FROM ai_notes WHERE kind = ?1 AND digest_id = ?2 AND id NOT IN
               (SELECT id FROM ai_notes WHERE kind = ?1 AND digest_id = ?2 ORDER BY id DESC LIMIT 30)",
            params![kind, digest_id],
        )?;
        Ok(Note {
            id,
            kind: kind.into(),
            created,
            title: title.into(),
            text: text.into(),
            refs: refs.to_vec(),
            digest_id: digest_id.into(),
        })
    }

    /// Where a letter's AI chat is kept: (account, MSG_KEY), so it stays with
    /// the letter when it moves to another folder.
    pub fn chat_key(&self, id: i64) -> Result<(String, String)> {
        Ok(self.conn().query_row(
            &format!("SELECT m.account_id, {MSG_KEY} FROM messages m WHERE m.id = ?1"),
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    /// A place's chats, newest first: (id, updated, turns).
    pub fn chats(&self, place: &(String, String)) -> Result<Vec<(String, i64, String)>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT id, updated, turns_json FROM ai_threads WHERE account_id = ?1 AND msg_key = ?2
             ORDER BY updated DESC",
        )?;
        let rows = st.query_map(params![place.0, place.1], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A chat's turns, if it is this place's.
    pub fn chat_get(&self, place: &(String, String), id: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT turns_json FROM ai_threads WHERE id = ?1 AND account_id = ?2 AND msg_key = ?3",
                params![id, place.0, place.1],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Keep a chat; a place keeps its `keep` newest, the older go.
    pub fn chat_set(
        &self,
        place: &(String, String),
        id: &str,
        turns_json: &str,
        keep: usize,
    ) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT OR REPLACE INTO ai_threads (id, account_id, msg_key, updated, turns_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                place.0,
                place.1,
                chrono::Utc::now().timestamp_millis(),
                turns_json
            ],
        )?;
        conn.execute(
            "DELETE FROM ai_threads WHERE account_id = ?1 AND msg_key = ?2 AND id NOT IN
               (SELECT id FROM ai_threads WHERE account_id = ?1 AND msg_key = ?2 ORDER BY updated DESC LIMIT ?3)",
            params![place.0, place.1, keep as i64],
        )?;
        Ok(())
    }

    pub fn chat_drop(&self, id: &str) -> Result<()> {
        self.conn()
            .execute("DELETE FROM ai_threads WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Every chat of a place: a deleted letter's.
    pub fn chats_drop(&self, place: &(String, String)) -> Result<()> {
        self.conn().execute(
            "DELETE FROM ai_threads WHERE account_id = ?1 AND msg_key = ?2",
            params![place.0, place.1],
        )?;
        Ok(())
    }

    /// A summary taken off the list takes its notes with it.
    pub fn notes_drop(&self, kind: &str, digest_id: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM ai_notes WHERE kind = ?1 AND digest_id = ?2",
            params![kind, digest_id],
        )?;
        Ok(())
    }

    pub fn notes(&self, kind: &str, limit: u32) -> Result<Vec<Note>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT id, kind, created, title, text, refs_json, digest_id FROM ai_notes WHERE kind = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![kind, limit], |r| {
            let refs: String = r.get(5)?;
            Ok(Note {
                id: r.get(0)?,
                kind: r.get(1)?,
                created: r.get(2)?,
                title: r.get(3)?,
                text: r.get(4)?,
                refs: serde_json::from_str(&refs).unwrap_or_default(),
                digest_id: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One issue of a summary, taken off by hand.
    pub fn note_delete(&self, id: i64) -> Result<()> {
        self.conn()
            .execute("DELETE FROM ai_notes WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- AI journal ------------------------------------------------------

    /// A new line for the letter known by `key`; lines past their time go.
    pub fn log_add(&self, e: &LogEntry, key: &str) -> Result<i64> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO ai_log (at, by, who, who_name, ai, account_id, msg_key, folder, from_, subject, answer, actions_json, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                e.at,
                e.by,
                e.who,
                e.who_name,
                e.ai,
                e.account_id,
                key,
                e.folder,
                e.from,
                e.subject,
                e.answer,
                serde_json::to_string(&e.actions)?,
                e.error
            ],
        )?;
        let id = conn.last_insert_rowid();
        let oldest = chrono::Utc::now().timestamp_millis() - LOG_KEEP_MS;
        conn.execute("DELETE FROM ai_log WHERE at < ?1", [oldest])?;
        Ok(id)
    }

    /// The journal, newest first.
    pub fn log_list(&self, q: &LogQuery) -> Result<Vec<LogEntry>> {
        let mut sql = format!("SELECT {LOG_COLS} FROM ai_log WHERE 1 = 1");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        let mut arg = |v: rusqlite::types::Value| {
            args.push(v);
            args.len()
        };
        if let Some(b) = q.before {
            sql += &format!(" AND at < ?{}", arg(b.into()));
        }
        if !q.who.is_empty() {
            sql += &format!(" AND who = ?{}", arg(q.who.clone().into()));
        }
        if q.errors {
            sql += " AND error IS NOT NULL";
        }
        for word in q.search.split_whitespace().take(8) {
            let n = arg(like_pattern(word).into());
            sql += &format!(
                " AND (subject LIKE ?{n} ESCAPE '\\' OR from_ LIKE ?{n} ESCAPE '\\' OR who_name LIKE ?{n} ESCAPE '\\'
                   OR answer LIKE ?{n} ESCAPE '\\' OR ai LIKE ?{n} ESCAPE '\\' OR folder LIKE ?{n} ESCAPE '\\'
                   OR actions_json LIKE ?{n} ESCAPE '\\' OR error LIKE ?{n} ESCAPE '\\')"
            );
        }
        sql += &format!(
            " ORDER BY at DESC, id DESC LIMIT {}",
            q.limit.clamp(1, 1000)
        );
        let conn = self.conn();
        let mut st = conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args), log_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What was done with this letter, newest first.
    pub fn log_for(&self, key: &(String, String)) -> Result<Vec<LogEntry>> {
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT {LOG_COLS} FROM ai_log WHERE account_id = ?1 AND msg_key = ?2 ORDER BY at DESC, id DESC LIMIT 50"
        ))?;
        let rows = st.query_map(params![key.0, key.1], log_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A line and the key of its letter.
    pub fn log_get(&self, id: i64) -> Result<Option<(LogEntry, String)>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {LOG_COLS}, msg_key FROM ai_log WHERE id = ?1"),
                [id],
                |r| Ok((log_row(r)?, r.get(14)?)),
            )
            .optional()?)
    }

    pub fn log_set_undone(&self, id: i64) -> Result<()> {
        self.conn()
            .execute("UPDATE ai_log SET undone = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Lines taken off by hand; none given: the whole journal.
    pub fn log_delete(&self, ids: Option<&[i64]>) -> Result<()> {
        let conn = self.conn();
        match ids {
            None => conn.execute("DELETE FROM ai_log", [])?,
            Some(ids) => {
                let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                conn.execute(&format!("DELETE FROM ai_log WHERE id IN ({list})"), [])?
            }
        };
        Ok(())
    }

    /// The cached copy of the letter known by `key`, wherever it is now: a
    /// folder of its own before a copy in "All Mail" and the like.
    pub fn find_by_key(&self, account_id: &str, key: &str) -> Result<Option<i64>> {
        let conn = self.conn();
        if let Some(rest) = key.strip_prefix("u:") {
            let Some((folder, uid)) = rest.rsplit_once('/') else {
                return Ok(None);
            };
            return Ok(conn
                .query_row(
                    "SELECT id FROM messages WHERE account_id = ?1 AND folder = ?2 AND uid = ?3",
                    params![account_id, folder, uid.parse::<u32>().unwrap_or(0)],
                    |r| r.get(0),
                )
                .optional()?);
        }
        let id = key.trim_matches(|c| c == '<' || c == '>');
        Ok(conn
            .query_row(
                &format!(
                    "SELECT m.id FROM messages m
                     LEFT JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder
                     WHERE m.account_id = ?1 AND (m.message_id = ?2 OR m.message_id = ?3)
                     ORDER BY COALESCE(f.role, '') IN {DUP_ROLES}, m.id DESC LIMIT 1"
                ),
                params![account_id, id, format!("<{id}>")],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Labels by the letter's key, for when no copy of it is cached.
    pub fn set_label_key(&self, account_id: &str, key: &str, label: &str, on: bool) -> Result<()> {
        let conn = self.conn();
        if on {
            conn.execute(
                "INSERT OR IGNORE INTO labels (account_id, msg_key, label) VALUES (?1, ?2, ?3)",
                params![account_id, key, label],
            )?;
        } else {
            conn.execute(
                "DELETE FROM labels WHERE account_id = ?1 AND msg_key = ?2 AND label = ?3",
                params![account_id, key, label],
            )?;
        }
        Ok(())
    }

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
        Ok(())
    }

    /// Messages that arrived in these folders since `since` (Unix ms), newest
    /// first: what a daily summary covers.
    pub fn arrived(
        &self,
        folders: &[(String, String)],
        since: i64,
        limit: u32,
    ) -> Result<Vec<MessageSummary>> {
        if folders.is_empty() {
            return Ok(vec![]);
        }
        let one = vec!["(m.account_id = ? AND m.folder = ?)"; folders.len()].join(" OR ");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        for (a, p) in folders {
            args.push(a.clone().into());
            args.push(p.clone().into());
        }
        args.push(since.into());
        args.push(i64::from(limit).into());
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM messages m WHERE ({one}) AND m.date >= ? ORDER BY m.date DESC LIMIT ?"
        ))?;
        let rows = st.query_map(params_from_iter(args.iter()), summary_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Other messages of the same conversation (by Message-ID, In-Reply-To
    /// and References), oldest first, copies counted once.
    pub fn thread(&self, id: i64, limit: u32) -> Result<Vec<MessageSummary>> {
        let conn = self.conn();
        let (mid, irt, refs, account): (String, String, String, String) = conn.query_row(
            "SELECT message_id, in_reply_to, refs, account_id FROM messages WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let mut ids: Vec<String> = refs
            .split_whitespace()
            .chain(irt.split_whitespace())
            .map(str::to_string)
            .collect();
        if !mid.is_empty() {
            ids.push(mid.clone());
        }
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            return Ok(vec![]);
        }
        // Messages that are one of these, or answer one of these.
        let ph = vec!["?"; ids.len()].join(",");
        let likes = vec!["m.refs LIKE ? ESCAPE '\\'"; ids.len()].join(" OR ");
        let mut args: Vec<rusqlite::types::Value> = vec![account.into()];
        args.extend(ids.iter().map(|i| i.clone().into()));
        args.extend(ids.iter().map(|i| i.clone().into()));
        args.extend(ids.iter().map(|i| like_pattern(i).into()));
        args.push(i64::from(limit).into());
        let mut st = conn.prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM (
               SELECT m.*, ROW_NUMBER() OVER (
                   PARTITION BY COALESCE(NULLIF(m.message_id, ''), 'id' || m.id) ORDER BY m.id) AS rn
               FROM messages m JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder
               WHERE m.account_id = ? AND COALESCE(f.role, '') NOT IN {DUP_ROLES}
                 AND (m.message_id IN ({ph}) OR m.in_reply_to IN ({ph}) OR {likes})
             ) m WHERE m.rn = 1 ORDER BY m.date LIMIT ?"
        ))?;
        let rows = st.query_map(params_from_iter(args.iter()), summary_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- full-text index -------------------------------------------------

    /// Index the next messages cached before the index existed. Returns false
    /// once there is nothing left.
    pub fn fts_catch_up(&self, batch: usize) -> Result<bool> {
        let conn = self.conn();
        let meta = |k: &str| -> rusqlite::Result<i64> {
            conn.query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key = ?1",
                [k],
                |r| r.get(0),
            )
            .optional()
            .map(|v| v.unwrap_or(0))
        };
        let (upto, done) = (meta("fts_upto")?, meta("fts_done")?);
        if done >= upto {
            return Ok(false);
        }
        let rows: Vec<(i64, Option<String>, Option<String>)> = {
            let mut st = conn.prepare(
                "SELECT m.id, b.text, b.html FROM messages m LEFT JOIN bodies b ON b.msg_id = m.id
                 WHERE m.id > ?1 AND m.id <= ?2 ORDER BY m.id LIMIT ?3",
            )?;
            let rows = st.query_map(params![done, upto, batch as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let last = rows.last().map(|r| r.0).unwrap_or(upto);
        let tx = conn.unchecked_transaction()?;
        {
            let mut st = tx.prepare(&format!(
                "INSERT OR REPLACE INTO msg_fts (rowid, subject, people, body)
                 SELECT m.id, m.subject, {FTS_PEOPLE}, COALESCE(?2, m.preview) FROM messages m WHERE m.id = ?1"
            ))?;
            for (id, text, html) in rows {
                let body = (text.is_some() || html.is_some()).then(|| {
                    fts_text(&Body {
                        html,
                        text,
                        attachments: vec![],
                        cc: vec![],
                        reply_to: vec![],
                        has_remote: false,
                        invite: false,
                        pgp: String::new(),
                    })
                });
                st.execute(params![id, body])?;
            }
        }
        tx.execute("UPDATE meta SET value = ?1 WHERE key = 'fts_done'", [last])?;
        tx.commit()?;
        Ok(last < upto)
    }

    /// Cached messages without their text, newest first: (id, account, folder,
    /// uid), for reading offline and searching the text. Copies, Trash, Spam
    /// and messages over `max_size` bytes are left out.
    pub fn bodiless(
        &self,
        account_id: &str,
        since: i64,
        max_size: i64,
        limit: u32,
    ) -> Result<Vec<(i64, String, u32)>> {
        let conn = self.conn();
        let mut st = conn.prepare(&format!(
            "SELECT m.id, m.folder, m.uid FROM messages m
             JOIN folders f ON f.account_id = m.account_id AND f.path = m.folder
             LEFT JOIN bodies b ON b.msg_id = m.id
             WHERE m.account_id = ?1 AND b.msg_id IS NULL AND m.date >= ?2 AND m.size <= ?3
               AND COALESCE(f.role, '') NOT IN {DUP_ROLES} AND COALESCE(f.role, '') NOT IN ('trash','junk')
             ORDER BY m.date DESC LIMIT ?4"
        ))?;
        let rows = st.query_map(params![account_id, since, max_size, limit], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(uid: u32, from: &str, subject: &str) -> NewMessage {
        NewMessage {
            uid,
            message_id: format!("<{uid}.{subject}@test>"),
            in_reply_to: String::new(),
            references: String::new(),
            subject: subject.into(),
            from: Addr {
                name: String::new(),
                address: from.into(),
            },
            to: vec![],
            cc: vec![],
            date: uid as i64,
            seen: false,
            flagged: false,
            answered: false,
            has_attachments: false,
            preview: String::new(),
            size: 100,
        }
    }

    fn inbox_db(name: &str) -> (Db, PathBuf) {
        let dir = std::env::temp_dir().join(format!("vistivka-db-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        let inbox = FolderRow {
            path: "INBOX".into(),
            name: "INBOX".into(),
            role: Some("inbox".into()),
            selectable: true,
            depth: 0,
            sort: 0,
            unseen: None,
            total: None,
        };
        db.replace_folders("a", std::slice::from_ref(&inbox))
            .unwrap();
        (db, dir)
    }

    fn search(db: &Db, q: &str) -> Vec<String> {
        db.list(&ListRequest {
            view: View::AllInbox,
            search: q.into(),
            limit: 100,
        })
        .unwrap()
        .into_iter()
        .map(|m| m.subject)
        .collect()
    }

    #[test]
    fn a_chat_stays_with_its_letter() {
        let (db, dir) = inbox_db("chat");
        db.insert_messages(
            "a",
            "INBOX",
            &[msg(1, "x@test", "One"), msg(2, "y@test", "Two")],
        )
        .unwrap();
        let ids: Vec<i64> = db
            .by_uids("a", "INBOX", &[1, 2])
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect();
        let one = db.chat_key(ids[0]).unwrap();
        assert_eq!(one, ("a".to_string(), "<1.One@test>".to_string()));
        db.chat_set(&one, "c1", "[1]", 20).unwrap();
        db.chat_set(&one, "c2", "[2]", 20).unwrap();
        // The same letter in another folder (moved, or a copy) finds it by its Message-ID.
        let copy = NewMessage {
            message_id: "<1.One@test>".into(),
            ..msg(7, "x@test", "One")
        };
        db.insert_messages("a", "Archive", &[copy]).unwrap();
        let moved = db.by_uids("a", "Archive", &[7]).unwrap()[0].id;
        let again = db.chat_key(moved).unwrap();
        assert_eq!(db.chat_get(&again, "c1").unwrap().as_deref(), Some("[1]"));
        assert_eq!(db.chats(&again).unwrap().len(), 2);
        // Another letter neither lists nor opens them.
        let other = db.chat_key(ids[1]).unwrap();
        assert!(db.chats(&other).unwrap().is_empty());
        assert_eq!(db.chat_get(&other, "c1").unwrap(), None);
        // A place keeps its newest only.
        db.chat_set(&one, "c3", "[3]", 2).unwrap();
        let left: Vec<String> = db.chats(&one).unwrap().into_iter().map(|c| c.0).collect();
        assert_eq!(left.len(), 2);
        assert!(left.contains(&"c3".to_string()));
        db.chat_drop("c3").unwrap();
        assert_eq!(db.chats(&one).unwrap().len(), 1);
        db.chats_drop(&again).unwrap();
        assert!(db.chats(&one).unwrap().is_empty());
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn full_text_search() {
        let (db, dir) = inbox_db("fts");
        db.insert_messages(
            "a",
            "INBOX",
            &[
                NewMessage {
                    preview: "Летит кукурузник над полем".into(),
                    to: vec![Addr {
                        name: "Олена Коваль".into(),
                        address: "olena@firma.example".into(),
                    }],
                    ..msg(1, "pilot@air.example", "Звіт за листопад")
                },
                msg(2, "boss@work.example", "Budget 2027"),
                msg(3, "news@shop.example", "Résumé of the week"),
            ],
        )
        .unwrap();
        assert_eq!(search(&db, "кукуруз"), ["Звіт за листопад"]);
        assert_eq!(search(&db, "ЗВІТ листопад"), ["Звіт за листопад"]);
        assert_eq!(search(&db, "коваль"), ["Звіт за листопад"]);
        assert_eq!(search(&db, "olena@firma"), ["Звіт за листопад"]);
        assert_eq!(search(&db, "budget"), ["Budget 2027"]);
        assert_eq!(search(&db, "resume"), ["Résumé of the week"]);
        assert!(search(&db, "budget кукурузник").is_empty());
        // Quotes and operators are taken as words, not as FTS syntax.
        assert!(search(&db, "\"budget OR NEAR(").is_empty());
        assert_eq!(search(&db, "\"budget\""), ["Budget 2027"]);
        // Only punctuation: a plain substring search.
        assert_eq!(search(&db, "@work."), ["Budget 2027"]);

        // The text of an opened message is searchable too.
        let id = db.by_uids("a", "INBOX", &[2]).unwrap()[0].id;
        db.save_body(
            id,
            &Body {
                html: Some("<p>Квартальний <b>прогноз</b> витрат</p>".into()),
                text: None,
                attachments: vec![],
                cc: vec![],
                reply_to: vec![],
                has_remote: false,
                invite: false,
                pgp: String::new(),
            },
        )
        .unwrap();
        assert_eq!(search(&db, "прогноз витрат"), ["Budget 2027"]);
        assert_eq!(search(&db, "budget"), ["Budget 2027"]);

        // Gone from the cache, gone from the index.
        db.delete_uids("a", "INBOX", &[2]).unwrap();
        assert!(search(&db, "прогноз").is_empty());
        let n: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM msg_fts WHERE msg_fts MATCH 'budget'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mail_cached_before_the_index_is_indexed_later() {
        let dir = std::env::temp_dir().join(format!("vistivka-db-ftsold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mail.db");
        {
            // A cache from before the index.
            let db = Db::open(&path).unwrap();
            let inbox = FolderRow {
                path: "INBOX".into(),
                name: "INBOX".into(),
                role: Some("inbox".into()),
                selectable: true,
                depth: 0,
                sort: 0,
                unseen: None,
                total: None,
            };
            db.replace_folders("a", std::slice::from_ref(&inbox))
                .unwrap();
            let many: Vec<NewMessage> = (1..=1200)
                .map(|u| msg(u, "x@test.example", &format!("letter{u} zebra")))
                .collect();
            db.insert_messages("a", "INBOX", &many).unwrap();
            let c = db.conn();
            c.execute_batch("DROP TABLE msg_fts; DROP TRIGGER msg_fts_ins; DROP TRIGGER msg_fts_del; DELETE FROM meta;")
                .unwrap();
        }
        let db = Db::open(&path).unwrap();
        db.insert_messages("a", "INBOX", &[msg(5000, "y@test.example", "new zebra")])
            .unwrap();
        // The new one at once, the old ones once caught up.
        assert_eq!(search(&db, "zebra"), ["new zebra"]);
        let mut rounds = 0;
        while db.fts_catch_up(500).unwrap() {
            rounds += 1;
        }
        assert_eq!(rounds, 2);
        assert!(!db.fts_catch_up(500).unwrap());
        assert_eq!(search(&db, "zebra").len(), 100);
        assert_eq!(search(&db, "letter777"), ["letter777 zebra"]);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_leaves_out_trash_and_spam() {
        let dir = std::env::temp_dir().join(format!("vistivka-db-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        let folder = |path: &str, role: &str| FolderRow {
            path: path.into(),
            name: path.into(),
            role: Some(role.into()),
            selectable: true,
            depth: 0,
            sort: 0,
            unseen: None,
            total: None,
        };
        db.replace_folders(
            "a",
            &[
                folder("INBOX", "inbox"),
                folder("Trash", "trash"),
                folder("Spam", "junk"),
            ],
        )
        .unwrap();
        db.insert_messages("a", "INBOX", &[msg(1, "x@test.example", "kept")])
            .unwrap();
        db.insert_messages("a", "Trash", &[msg(2, "x@test.example", "deleted")])
            .unwrap();
        db.insert_messages("a", "Spam", &[msg(3, "x@test.example", "spam")])
            .unwrap();
        let h = db.history("x@test.example", Some("a"), 50).unwrap();
        assert_eq!(
            h.iter().map(|m| m.subject.as_str()).collect::<Vec<_>>(),
            ["kept"]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_stays_in_one_mailbox() {
        let dir = std::env::temp_dir().join(format!("vistivka-db-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        let inbox = FolderRow {
            path: "INBOX".into(),
            name: "INBOX".into(),
            role: Some("inbox".into()),
            selectable: true,
            depth: 0,
            sort: 0,
            unseen: None,
            total: None,
        };
        for acc in ["a", "b"] {
            db.replace_folders(acc, std::slice::from_ref(&inbox))
                .unwrap();
        }
        db.insert_messages(
            "a",
            "INBOX",
            &[
                msg(1, "x@test.example", "one"),
                msg(2, "x@test.example", "two"),
            ],
        )
        .unwrap();
        db.insert_messages("b", "INBOX", &[msg(1, "x@test.example", "three")])
            .unwrap();
        assert_eq!(db.history("x@test.example", None, 50).unwrap().len(), 3);
        let a = db.history("x@test.example", Some("a"), 50).unwrap();
        assert_eq!(
            a.iter().map(|m| m.subject.as_str()).collect::<Vec<_>>(),
            ["two", "one"]
        );
        assert_eq!(
            db.history("X@Test.Example", Some("b"), 50).unwrap().len(),
            1
        );
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn correspondents_in_scope() {
        let (db, dir) = inbox_db("people");
        let mut sent = msg(3, "me@test.example", "re");
        sent.to = vec![Addr {
            name: "Olena".into(),
            address: "olena@test.example".into(),
        }];
        db.replace_folders(
            "a",
            &[
                FolderRow {
                    path: "INBOX".into(),
                    name: "INBOX".into(),
                    role: Some("inbox".into()),
                    selectable: true,
                    depth: 0,
                    sort: 0,
                    unseen: None,
                    total: None,
                },
                FolderRow {
                    path: "Sent".into(),
                    name: "Sent".into(),
                    role: Some("sent".into()),
                    selectable: true,
                    depth: 0,
                    sort: 1,
                    unseen: None,
                    total: None,
                },
            ],
        )
        .unwrap();
        db.insert_messages(
            "a",
            "INBOX",
            &[
                msg(1, "olena@test.example", "hi"),
                msg(2, "news_1@test.example", "n"),
            ],
        )
        .unwrap();
        db.insert_messages("a", "Sent", &[sent]).unwrap();
        let acc = vec!["a".to_string()];
        let all = db.correspondents("", &acc, None, 10).unwrap();
        // Olena: one message from her, one to her; the most frequent first.
        assert_eq!(all[0].1, "olena@test.example");
        assert_eq!((all[0].0.as_str(), all[0].2), ("Olena", 2));
        // "_" is a letter here, not a wildcard.
        assert_eq!(db.correspondents("s_1", &acc, None, 10).unwrap().len(), 1);
        assert_eq!(db.correspondents("ws1", &acc, None, 10).unwrap().len(), 0);
        // Only the inbox: what was written to her does not count.
        let inbox = [("a".to_string(), "INBOX".to_string())];
        let only = db.correspondents("olena", &acc, Some(&inbox), 10).unwrap();
        assert_eq!(only[0].2, 1);
        assert!(db.correspondents("", &[], None, 10).unwrap().is_empty());
        assert!(db
            .correspondents("", &acc, Some(&[]), 10)
            .unwrap()
            .is_empty());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleared_mail_gives_room_back() {
        let dir = std::env::temp_dir().join(format!("vistivka-db-compact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mail.db");
        // An older file, made before auto_vacuum was set.
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
            c.execute_batch(SCHEMA).unwrap();
        }
        let db = Db::open(&path).unwrap();
        let inbox = FolderRow {
            path: "INBOX".into(),
            name: "INBOX".into(),
            role: Some("inbox".into()),
            selectable: true,
            depth: 0,
            sort: 0,
            unseen: None,
            total: None,
        };
        for acc in ["a", "b"] {
            db.replace_folders(acc, std::slice::from_ref(&inbox))
                .unwrap();
        }
        let many: Vec<NewMessage> = (1..=2000)
            .map(|u| NewMessage {
                preview: "p".repeat(500),
                ..msg(u, "x@test.example", "s")
            })
            .collect();
        db.insert_messages("a", "INBOX", &many).unwrap();
        db.insert_messages("b", "INBOX", &many[..10]).unwrap();
        let (a_bytes, a_count) = db.account_size("a").unwrap();
        assert_eq!(a_count, 2000);
        assert!(a_bytes > 2000 * 500, "{a_bytes}");
        assert!(db.account_size("b").unwrap().0 < a_bytes / 100);
        db.checkpoint();
        let before = db.disk_size();
        db.clear_account_cache("a").unwrap();
        db.compact().unwrap();
        let after = db.disk_size();
        assert!(after < before / 2, "{before} -> {after}");
        assert_eq!(db.account_size("a").unwrap(), (0, 0));
        assert_eq!(db.account_size("b").unwrap().1, 10);
        let mode: i64 = db
            .conn()
            .query_row("PRAGMA auto_vacuum", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 2);
        // Later rounds are incremental.
        db.insert_messages("a", "INBOX", &many).unwrap();
        db.checkpoint();
        let full = db.disk_size();
        db.delete_account("a").unwrap();
        db.compact().unwrap();
        assert!(db.disk_size() < full / 2);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_file_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("vistivka-db-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mail.db");
        for round in 0..2 {
            std::fs::write(&path, vec![b'x'; 5000 + round]).unwrap();
            let db = Db::open_or_reset(&path).unwrap();
            assert!(db.account_ids().unwrap().is_empty());
            drop(db);
            assert_eq!(
                std::fs::metadata(dir.join("mail.db.broken")).unwrap().len(),
                5000 + round as u64
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
