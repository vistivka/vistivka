//! The AI journal: what the app's AI rules and AI programs (through the MCP
//! server) did with which letter, so a flag or a move has a visible cause and
//! can be taken back. Kept in the database for 90 days; the letter's text is
//! never in it, only who sent it and its subject.

use anyhow::{anyhow, bail, Result};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::{set_flag, with_fg};
use crate::db::{LogEntry, LogQuery};
use crate::models::{Addr, MessageSummary};
use crate::{imap, sync, AppState};

type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// A letter as it was before anything was done with it: its key outlives a move.
#[derive(Clone, Default)]
pub struct Letter {
    pub account_id: String,
    pub key: String,
    pub folder: String,
    pub from: String,
    pub subject: String,
}

fn person(a: &Addr) -> String {
    if a.name.is_empty() {
        a.address.clone()
    } else {
        a.name.clone()
    }
}

impl Letter {
    pub fn of(st: &AppState, m: &MessageSummary) -> Letter {
        Letter {
            account_id: m.account_id.clone(),
            key: st.db.chat_key(m.id).map(|k| k.1).unwrap_or_default(),
            folder: m.folder.clone(),
            from: person(&m.from),
            subject: m.subject.clone(),
        }
    }

    /// A letter that is not in the mailbox yet: written or sent by an AI program.
    pub fn outgoing(account_id: &str, to: &str, subject: &str) -> Letter {
        Letter {
            account_id: account_id.into(),
            from: format!("→ {}", to.trim()),
            subject: subject.into(),
            ..Default::default()
        }
    }
}

/// Who did it.
pub struct By<'a> {
    /// "rule" or "mcp".
    pub kind: &'a str,
    pub who: &'a str,
    pub who_name: &'a str,
    pub ai: &'a str,
}

pub fn write(
    app: &AppHandle,
    by: &By,
    l: &Letter,
    answer: &str,
    actions: Vec<String>,
    error: Option<String>,
) {
    let st = app.state::<AppState>();
    let mut e = LogEntry {
        at: chrono::Utc::now().timestamp_millis(),
        by: by.kind.into(),
        who: by.who.into(),
        who_name: by.who_name.into(),
        ai: by.ai.into(),
        account_id: l.account_id.clone(),
        folder: l.folder.clone(),
        from: l.from.clone(),
        subject: l.subject.clone(),
        answer: answer.into(),
        actions,
        error,
        ..Default::default()
    };
    match st.db.log_add(&e, &l.key) {
        Ok(id) => {
            e.id = id;
            let _ = app.emit("ai-log", e);
        }
        Err(err) => log::warn!("AI journal: {err:#}"),
    }
}

/// The flags an undo puts back, from what was done.
fn flags_back(actions: &[String]) -> Vec<(&'static str, bool)> {
    actions
        .iter()
        .filter_map(|a| match a.as_str() {
            "read" => Some(("seen", false)),
            "unread" => Some(("seen", true)),
            "flag" => Some(("flagged", false)),
            "unflag" => Some(("flagged", true)),
            _ => None,
        })
        .collect()
}

/// Where the letter was moved to, if it was.
fn moved_to(actions: &[String]) -> Option<&str> {
    actions
        .iter()
        .find_map(|a| a.strip_prefix("move:").or_else(|| a.strip_prefix("trash:")))
}

/// A Message-ID fit to go into an IMAP search: it comes from the mail, so
/// nothing that could end the quoted string or the command gets through.
fn searchable(key: &str) -> Option<String> {
    if key.starts_with("u:") {
        return None;
    }
    let id: String = key
        .trim_matches(|c| c == '<' || c == '>')
        .chars()
        .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\')
        .collect();
    (!id.is_empty()).then_some(id)
}

async fn undo(app: &AppHandle, st: &AppState, id: i64) -> Result<LogEntry> {
    let (mut e, key) = st.db.log_get(id)?.ok_or_else(|| anyhow!("LOG_GONE"))?;
    if e.undone {
        return Ok(e);
    }
    let flags = flags_back(&e.actions);
    match moved_to(&e.actions) {
        Some(dest) => move_back(app, st, &e, &key, dest, &flags).await?,
        None if !flags.is_empty() => {
            let mid = st
                .db
                .find_by_key(&e.account_id, &key)?
                .ok_or_else(|| anyhow!("LOG_GONE"))?;
            for (column, value) in flags {
                set_flag(app, st, &[mid], column, value).await?;
            }
        }
        None => {}
    }
    for a in &e.actions {
        if let Some(l) = a.strip_prefix("label:") {
            st.db.set_label_key(&e.account_id, &key, l, false)?;
        } else if let Some(l) = a.strip_prefix("unlabel:") {
            st.db.set_label_key(&e.account_id, &key, l, true)?;
        }
    }
    st.db.log_set_undone(id)?;
    sync::emit_changed(app, Some(&e.account_id), false, true);
    e.undone = true;
    // The journal, the letter's panel and the rule's settings show it too.
    let _ = app.emit("ai-log", e.clone());
    Ok(e)
}

/// Back to the folder it was taken from, with its flags as they were. The
/// copy there may not be cached (folders off the watch list are fetched on
/// demand), so it is looked up on the server by its Message-ID.
async fn move_back(
    app: &AppHandle,
    st: &AppState,
    e: &LogEntry,
    key: &str,
    dest: &str,
    flags: &[(&'static str, bool)],
) -> Result<()> {
    let Some(mid) = searchable(key) else {
        bail!("LOG_NO_ID");
    };
    let copy_only = st.db.folder_role(&e.account_id, dest)?.as_deref() == Some("all");
    let (from, home, flags) = (dest.to_string(), e.folder.clone(), flags.to_vec());
    let uids = with_fg(st, &e.account_id, move |c| {
        Box::pin(async move {
            let uids = c
                .uid_search(&from, &format!("HEADER Message-ID \"{mid}\""))
                .await?;
            if uids.is_empty() {
                return Ok(uids);
            }
            let set = imap::uid_set(&uids);
            for (column, on) in &flags {
                let flag = if *column == "seen" {
                    "\\Seen"
                } else {
                    "\\Flagged"
                };
                let sign = if *on { "+" } else { "-" };
                c.store(&from, &set, &format!("{sign}FLAGS.SILENT ({flag})"))
                    .await?;
            }
            if copy_only {
                c.copy_uids(&from, &set, &home).await?;
            } else {
                c.move_uids(&from, &set, &home).await?;
            }
            Ok(uids)
        })
    })
    .await?;
    if uids.is_empty() {
        bail!("LOG_NOT_THERE: {dest}");
    }
    if !copy_only {
        st.db.delete_uids(&e.account_id, dest, &uids)?;
    }
    // Shown where it is back now, not at the next round.
    if let Ok(acc) = st.store.account(&e.account_id) {
        let (app, folder) = (app.clone(), e.folder.clone());
        tauri::async_runtime::spawn(async move {
            if let Err(err) = sync::sync_one_folder(&app, &acc, &folder).await {
                log::warn!("after an undo: {err:#}");
            }
        });
    }
    Ok(())
}

// ---- commands ---------------------------------------------------------------------------

#[tauri::command]
pub fn ai_log_list(state: State<'_, AppState>, query: LogQuery) -> CmdResult<Vec<LogEntry>> {
    state.db.log_list(&query).map_err(err)
}

/// What AI did with this letter.
#[tauri::command]
pub fn ai_log_for(state: State<'_, AppState>, id: i64) -> CmdResult<Vec<LogEntry>> {
    let key = state.db.chat_key(id).map_err(err)?;
    state.db.log_for(&key).map_err(err)
}

/// The letter a line is about, wherever it is now; none if it is not cached
/// (deleted, or in a folder not fetched yet).
#[tauri::command]
pub fn ai_log_letter(state: State<'_, AppState>, id: i64) -> CmdResult<Option<i64>> {
    let Some((e, key)) = state.db.log_get(id).map_err(err)? else {
        return Ok(None);
    };
    if key.is_empty() {
        return Ok(None);
    }
    state.db.find_by_key(&e.account_id, &key).map_err(err)
}

#[tauri::command]
pub async fn ai_log_undo(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<LogEntry> {
    undo(&app, &state, id).await.map_err(err)
}

/// Lines taken off; none given: the whole journal.
#[tauri::command]
pub fn ai_log_delete(state: State<'_, AppState>, ids: Option<Vec<i64>>) -> CmdResult<()> {
    state.db.log_delete(ids.as_deref()).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_to_take_back() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            flags_back(&a(&["read", "label:l1", "flag", "notify"])),
            vec![("seen", false), ("flagged", false)]
        );
        assert_eq!(
            flags_back(&a(&["unread", "unflag"])),
            vec![("seen", true), ("flagged", true)]
        );
        assert_eq!(moved_to(&a(&["read", "move:Archive"])), Some("Archive"));
        assert_eq!(
            moved_to(&a(&["trash:[Gmail]/Trash"])),
            Some("[Gmail]/Trash")
        );
        assert_eq!(moved_to(&a(&["deleted", "notify"])), None);
    }

    #[test]
    fn a_message_id_cannot_break_the_search() {
        assert_eq!(
            searchable("<abc@example.com>").as_deref(),
            Some("abc@example.com")
        );
        assert_eq!(
            searchable("x\" OR ALL\r\nA1 LOGOUT").as_deref(),
            Some("xORALLA1LOGOUT")
        );
        assert_eq!(searchable("u:INBOX/12"), None);
        assert_eq!(searchable("<>"), None);
    }

    #[test]
    fn the_journal_keeps_lines_by_letter() {
        let dir = std::env::temp_dir().join(format!("vistivka-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("t.db")).unwrap();
        let mut e = LogEntry {
            at: chrono::Utc::now().timestamp_millis(),
            by: "rule".into(),
            who: "r1".into(),
            who_name: "Счета".into(),
            ai: "Claude".into(),
            account_id: "a1".into(),
            folder: "INBOX".into(),
            from: "Bank".into(),
            subject: "Invoice 12".into(),
            answer: "yes".into(),
            actions: vec!["flag".into(), "move:Archive".into()],
            ..Default::default()
        };
        let first = db.log_add(&e, "<m1@x>").unwrap();
        e.subject = "Other".into();
        e.at -= crate::db::LOG_KEEP_MS + 1;
        db.log_add(&e, "<m2@x>").unwrap();
        // The second line was past its time when written: gone at once.
        let all = db
            .log_list(&LogQuery {
                limit: 50,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].actions, vec!["flag", "move:Archive"]);
        let found = db
            .log_list(&LogQuery {
                search: "invoice claude".into(),
                limit: 50,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(found.len(), 1);
        let none = db
            .log_list(&LogQuery {
                search: "100%".into(),
                limit: 50,
                ..Default::default()
            })
            .unwrap();
        assert!(none.is_empty());
        assert_eq!(
            db.log_for(&("a1".into(), "<m1@x>".into())).unwrap().len(),
            1
        );
        db.log_set_undone(first).unwrap();
        assert!(db.log_get(first).unwrap().unwrap().0.undone);
        db.log_delete(Some(&[first])).unwrap();
        assert!(db.log_get(first).unwrap().is_none());
    }
}
