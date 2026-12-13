//! Drafts: what is being written is kept as it is typed, first on this computer
//! (it survives a crash, a power cut, no network) and then in the mailbox's
//! Drafts folder, where a newer version replaces the one before (same
//! Message-ID). Without a connection the copy here waits and goes to the server
//! on a later try, like the outbox.

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use mail_parser::{AddressList, MessageParser, TextList};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::{fetch_raw, load_attachments, with_fg_retry};
use crate::mailparse::{self, escape_html};
use crate::models::*;
use crate::{imap, smtp, sync, AppState};

type CmdResult<T> = Result<T, String>;

/// One push at a time: two copies of one draft never race to the server.
static PUSHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A lost connection is noticed this soon (the copy here is kept anyway).
const SERVER_WAIT: Duration = Duration::from_secs(30);
/// A draft with attachments is a big upload: to the server at most this often
/// (on this computer every version is kept at once all the same).
const HEAVY_EVERY: Duration = Duration::from_secs(60);

/// When each draft last reached the server.
static LAST_PUSH: std::sync::Mutex<Option<std::collections::HashMap<String, std::time::Instant>>> =
    std::sync::Mutex::new(None);

/// How long to hold a version with attachments back, if at all.
fn heavy_wait(st: &AppState, id: &str) -> Option<Duration> {
    let Some(Job::Save { message, .. }) = waiting(st, id) else {
        return None;
    };
    if message.attachments.is_empty() && message.forward_attachments.is_empty() {
        return None;
    }
    let last = *LAST_PUSH
        .lock()
        .unwrap()
        .get_or_insert_with(Default::default)
        .get(id)?;
    HEAVY_EVERY
        .checked_sub(last.elapsed())
        .filter(|w| !w.is_zero())
}

/// What waits in the local `drafts` table.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Job {
    /// Put this version into Drafts and remove the draft from `elsewhere`:
    /// mailboxes it was saved in before the sender was changed.
    #[serde(rename_all = "camelCase")]
    Save {
        message: Box<OutgoingMessage>,
        #[serde(default)]
        elsewhere: Vec<String>,
    },
    /// Sent or thrown away: remove it from these mailboxes' Drafts.
    #[serde(rename_all = "camelCase")]
    Delete { accounts: Vec<String> },
}

impl Job {
    /// Every mailbox that may hold a copy of the draft on the server.
    fn accounts(&self) -> Vec<String> {
        match self {
            Job::Save { message, elsewhere } => {
                let mut v = elsewhere.clone();
                v.push(message.account_id.clone());
                v
            }
            Job::Delete { accounts } => accounts.clone(),
        }
    }
}

/// A draft kept on this computer only, for the outbox view.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingDraft {
    pub draft_id: String,
    pub account_id: String,
    pub subject: String,
    pub to: String,
    pub updated: i64,
    pub error: Option<String>,
}

fn changed(app: &AppHandle) {
    let _ = app.emit("drafts-changed", ());
}

fn union(mut a: Vec<String>, b: impl IntoIterator<Item = String>) -> Vec<String> {
    for x in b {
        if !x.is_empty() && !a.contains(&x) {
            a.push(x);
        }
    }
    a
}

/// What waits for this draft (a version not yet on the server).
fn waiting(st: &AppState, id: &str) -> Option<Job> {
    let (json, _) = st.db.draft_get(id).ok()??;
    serde_json::from_str(&json).ok()
}

/// Save a version on this computer (at once: it does not wait for the network)
/// and send it to the server in the background; "draft-pushed" tells how it went.
/// `elsewhere`: mailboxes it was saved in under another sender.
#[tauri::command]
pub fn draft_save(
    app: AppHandle,
    state: State<'_, AppState>,
    message: OutgoingMessage,
    elsewhere: Vec<String>,
) -> CmdResult<()> {
    let id = message
        .draft_id
        .clone()
        .filter(|d| !d.trim().is_empty())
        .ok_or("no draft id")?;
    let account = message.account_id.clone();
    // A version that did not reach the server yet may have been saved elsewhere.
    let before = waiting(&state, &id)
        .map(|j| j.accounts())
        .unwrap_or_default();
    let elsewhere: Vec<String> = union(elsewhere, before)
        .into_iter()
        .filter(|a| *a != account)
        .collect();
    let job = Job::Save {
        message: Box::new(message),
        elsewhere,
    };
    state
        .db
        .draft_put(
            &id,
            &account,
            &serde_json::to_string(&job).map_err(|e| e.to_string())?,
            None,
        )
        .map_err(|e| format!("{e:#}"))?;
    changed(&app);
    kick(&app, &id);
    Ok(())
}

/// A draft written elsewhere (by an AI program): kept here and put into the
/// mailbox's Drafts folder now. Without a connection it waits like any other;
/// false then.
pub async fn put(app: &AppHandle, message: OutgoingMessage) -> Result<bool> {
    let st = app.state::<AppState>();
    let id = message
        .draft_id
        .clone()
        .filter(|d| !d.trim().is_empty())
        .ok_or_else(|| anyhow!("no draft id"))?;
    let account = message.account_id.clone();
    let job = Job::Save {
        message: Box::new(message),
        elsewhere: vec![],
    };
    st.db
        .draft_put(&id, &account, &serde_json::to_string(&job)?, None)?;
    changed(app);
    Ok(push(app, &id).await.is_ok())
}

/// Throw a draft away (also once it is sent): from this computer at once, from
/// the server when it can be reached.
#[tauri::command]
pub fn draft_discard(
    app: AppHandle,
    state: State<'_, AppState>,
    draft_id: String,
    accounts: Vec<String>,
) {
    let before = waiting(&state, &draft_id)
        .map(|j| j.accounts())
        .unwrap_or_default();
    let accounts = union(vec![], accounts.into_iter().chain(before));
    let Some(first) = accounts.first().cloned() else {
        return;
    };
    let job = Job::Delete { accounts };
    if let Ok(json) = serde_json::to_string(&job) {
        if state.db.draft_put(&draft_id, &first, &json, None).is_ok() {
            changed(&app);
            kick(&app, &draft_id);
        }
    }
}

/// Encryption was turned on: the plain versions saved before come off the
/// servers (the encrypted draft stays on this computer only).
#[tauri::command]
pub fn draft_unshare(app: AppHandle, draft_id: String, accounts: Vec<String>) {
    tauri::async_runtime::spawn(async move {
        // After a push that may be on its way with a plain version.
        let _one = PUSHING.lock().await;
        let st = app.state::<AppState>();
        for a in &accounts {
            if let Err(e) = remove_from(&app, &st, a, &draft_id).await {
                log::warn!("plain draft in {a} stays: {e:#}");
            }
        }
        changed(&app);
    });
}

/// Drafts kept on this computer only (not thrown away).
#[tauri::command]
pub fn drafts_waiting(state: State<'_, AppState>) -> Vec<WaitingDraft> {
    let Ok(rows) = state.db.drafts_waiting() else {
        return vec![];
    };
    rows.into_iter()
        .filter_map(
            |(id, json, updated, error)| match serde_json::from_str(&json).ok()? {
                Job::Save { message, .. } => Some(WaitingDraft {
                    draft_id: id,
                    account_id: message.account_id,
                    subject: message.subject,
                    to: message.to,
                    updated,
                    error,
                }),
                Job::Delete { .. } => None,
            },
        )
        .collect()
}

/// Send what waits for every draft (every minute, with the outbox, and on "refresh").
pub async fn flush(app: &AppHandle) {
    let Ok(rows) = app.state::<AppState>().db.drafts_waiting() else {
        return;
    };
    for (id, ..) in rows {
        if let Err(e) = push(app, &id).await {
            log::info!("draft {id}: {e:#}");
        }
    }
}

/// Drafts with a push on the way; true: a newer version came meanwhile.
static ON_THE_WAY: std::sync::Mutex<Option<std::collections::HashMap<String, bool>>> =
    std::sync::Mutex::new(None);

/// Push this draft soon. While typing, versions come every few seconds: one push
/// runs at a time and takes the newest version when it starts.
fn kick(app: &AppHandle, id: &str) {
    {
        let mut map = ON_THE_WAY.lock().unwrap();
        let map = map.get_or_insert_with(Default::default);
        if let Some(newer) = map.get_mut(id) {
            *newer = true;
            return;
        }
        map.insert(id.to_string(), false);
    }
    let (app, id) = (app.clone(), id.to_string());
    tauri::async_runtime::spawn(async move {
        loop {
            if let Some(wait) = heavy_wait(&app.state::<AppState>(), &id) {
                tokio::time::sleep(wait).await;
            }
            let ok = push(&app, &id).await.is_ok();
            let mut map = ON_THE_WAY.lock().unwrap();
            let map = map.get_or_insert_with(Default::default);
            // Newer and the server answers: again. Without a network the minute
            // round takes it (the version here is safe).
            if ok && map.get(&id).copied().unwrap_or(false) {
                map.insert(id.clone(), false);
                continue;
            }
            map.remove(&id);
            break;
        }
    });
}

/// Bring the server up to date with what waits here for this draft.
async fn push(app: &AppHandle, id: &str) -> Result<()> {
    let _one = PUSHING.lock().await;
    let st = app.state::<AppState>();
    // Read now: a newer version may have come while waiting for the lock.
    let Some((json, updated)) = st.db.draft_get(id)? else {
        return Ok(());
    };
    let job: Job = serde_json::from_str(&json)?;
    // An encrypted letter's draft stays on this computer: on the server it
    // would be readable.
    if matches!(&job, Job::Save { message, .. } if message.encrypt) {
        return Ok(());
    }
    let result = match &job {
        Job::Save { message, elsewhere } => save_on_server(app, &st, id, message, elsewhere).await,
        Job::Delete { accounts } => {
            let mut r = Ok(());
            for a in accounts {
                if let Err(e) = remove_from(app, &st, a, id).await {
                    r = Err(e);
                }
            }
            r
        }
    };
    match &result {
        // Done, unless a newer version came meanwhile (it gets its own push).
        Ok(()) => st.db.draft_done(id, updated)?,
        Err(e) => st.db.draft_failed(id, &format!("{e:#}"))?,
    }
    changed(app);
    if let Job::Save { message, .. } = &job {
        let _ = app.emit(
            "draft-pushed",
            json!({
                "draftId": id,
                "accountId": message.account_id,
                "ok": result.is_ok(),
                "offline": result.as_ref().err().is_some_and(crate::net::is_offline),
                "error": result.as_ref().err().map(|e| format!("{e:#}")),
            }),
        );
    }
    result
}

fn drafts_folder(st: &AppState, account_id: &str) -> Result<String> {
    st.db
        .folder_by_role(account_id, "drafts")?
        .ok_or_else(|| anyhow!("this mailbox has no Drafts folder"))
}

async fn save_on_server(
    app: &AppHandle,
    st: &AppState,
    id: &str,
    m: &OutgoingMessage,
    elsewhere: &[String],
) -> Result<()> {
    let account = st.store.account(&m.account_id)?;
    let attachments = load_attachments(st, m, true).await?;
    let raw = smtp::build_draft(
        &account,
        smtp::Outgoing {
            to: &m.to,
            cc: &m.cc,
            bcc: &m.bcc,
            subject: &m.subject,
            html: &m.html,
            in_reply_to: m.in_reply_to.as_deref(),
            references: m.references.as_deref(),
            attachments,
        },
        id,
    )?;
    let folder = drafts_folder(st, &account.id)?;
    // Also the copies listed here: a server may index a new message for search late.
    let known = st.db.uids_with_message_id(&account.id, &folder, id)?;
    with_fg_retry(st, &account.id, SERVER_WAIT, |c| {
        let (f, key, raw, known) = (folder.clone(), id.to_string(), raw.clone(), known.clone());
        Box::pin(async move {
            // Earlier versions (also one whose upload was cut off) go once this one is in.
            let mut old = c.by_message_id(&f, &key).await?;
            old.extend(known);
            c.append(&f, "(\\Draft \\Seen)", &raw).await?;
            if !old.is_empty() {
                c.delete_uids(&f, &imap::uid_set(&old)).await?;
            }
            Ok(())
        })
    })
    .await?;
    LAST_PUSH
        .lock()
        .unwrap()
        .get_or_insert_with(Default::default)
        .insert(id.to_string(), std::time::Instant::now());
    // The sender changed: copies in the other mailboxes go too.
    for other in elsewhere {
        if let Err(e) = remove_from(app, st, other, id).await {
            log::warn!("draft in {other} stays: {e:#}");
        }
    }
    refresh(app, &account.id, &folder);
    Ok(())
}

async fn remove_from(app: &AppHandle, st: &AppState, account_id: &str, id: &str) -> Result<()> {
    // A mailbox removed meanwhile: nothing to do.
    if st.store.account(account_id).is_err() {
        return Ok(());
    }
    let folder = drafts_folder(st, account_id)?;
    let known = st.db.uids_with_message_id(account_id, &folder, id)?;
    with_fg_retry(st, account_id, SERVER_WAIT, |c| {
        let (f, key, known) = (folder.clone(), id.to_string(), known.clone());
        Box::pin(async move {
            let mut old = c.by_message_id(&f, &key).await?;
            old.extend(known);
            if !old.is_empty() {
                c.delete_uids(&f, &imap::uid_set(&old)).await?;
            }
            Ok(())
        })
    })
    .await?;
    refresh(app, account_id, &folder);
    Ok(())
}

/// The Drafts list follows (in the background).
fn refresh(app: &AppHandle, account_id: &str, folder: &str) {
    let (app, account_id, folder) = (app.clone(), account_id.to_string(), folder.to_string());
    tauri::async_runtime::spawn(async move {
        let Ok(acc) = app.state::<AppState>().store.account(&account_id) else {
            return;
        };
        if let Err(e) = sync::sync_one_folder(&app, &acc, &folder).await {
            log::info!("drafts refresh: {e:#}");
        }
    });
}

// ---- going on with a draft ---------------------------------------------------------

/// A compose window's content from a draft in the Drafts folder. Its attachments
/// are copied to a folder of their own, so later versions keep them.
pub async fn open(app: &AppHandle, st: &AppState, message_id: i64) -> Result<ComposeInit> {
    let s = st
        .db
        .summary(message_id)?
        .ok_or_else(|| anyhow!("message not found"))?;
    // Without the server the attachments and Bcc are unknown: a version saved from
    // a half-loaded draft would lose them.
    let raw = fetch_raw(st, &s.account_id, &s.folder, s.uid).await?;
    let mut init = from_raw(&raw, &s.account_id)?;
    let parsed = mailparse::parse_full(&raw)?;
    if !parsed.body.attachments.is_empty() {
        let dir = app
            .path()
            .app_cache_dir()?
            .join("draft-files")
            .join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir_all(&dir)?;
        for a in &parsed.body.attachments {
            let (name, _, data) = mailparse::attachment(&raw, a.index)?;
            let path = unique(&dir, &safe_name(&name));
            std::fs::write(&path, &data)?;
            init.attachments.push(LocalAttachment {
                path: path.to_string_lossy().to_string(),
                name,
                size: data.len() as u64,
            });
        }
    }
    if let Some(src) = init
        .in_reply_to
        .as_deref()
        .and_then(|r| st.db.by_message_id(&s.account_id, r).ok().flatten())
    {
        init.source_message_id = Some(src);
        init.replied = true;
    }
    if init.draft_id.is_empty() {
        let email = st
            .store
            .account(&s.account_id)
            .map(|a| a.email)
            .unwrap_or_default();
        init.draft_id = smtp::new_message_id(&email);
    }
    Ok(init)
}

/// A draft kept on this computer only (from the outbox view).
#[tauri::command]
pub async fn draft_open_waiting(
    app: AppHandle,
    state: State<'_, AppState>,
    draft_id: String,
) -> CmdResult<()> {
    let r: Result<ComposeInit> = async {
        let (json, _) = state
            .db
            .draft_get(&draft_id)?
            .ok_or_else(|| anyhow!("draft not found"))?;
        let Job::Save { message: m, .. } = serde_json::from_str(&json)? else {
            bail!("draft not found");
        };
        // A forward's own attachments are named from its original, when that is cached.
        let mut forward = vec![];
        if let (Some(src), false) = (m.source_message_id, m.forward_attachments.is_empty()) {
            if let Ok(Some(body)) = state.db.body(src) {
                forward = body.attachments;
            }
        }
        Ok(ComposeInit {
            mode: ComposeMode::Draft,
            account_id: m.account_id,
            to: m.to,
            cc: m.cc,
            bcc: m.bcc,
            subject: m.subject,
            html: m.html,
            in_reply_to: m.in_reply_to,
            references: m.references,
            source_message_id: m.source_message_id,
            forward_selected: m
                .forward_attachments
                .iter()
                .copied()
                .filter(|i| forward.iter().any(|a| a.index == *i))
                .collect(),
            forward_attachments: forward,
            attachments: m.attachments,
            replied: m.replied,
            draft_id,
            on_server: false,
            sign: m.sign,
            encrypt: m.encrypt,
        })
    }
    .await;
    let init = r.map_err(|e| format!("{e:#}"))?;
    crate::commands::open_compose(&app, &state, init)
}

/// The fields of a draft message.
fn from_raw(raw: &[u8], account_id: &str) -> Result<ComposeInit> {
    let msg = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| anyhow!("cannot parse the draft"))?;
    let list = |a: Option<AddressList<'_>>| -> String {
        a.map(|a| {
            a.mailboxes()
                .filter_map(|x| {
                    let addr = x.address()?.trim();
                    Some(match x.name().map(str::trim).filter(|n| !n.is_empty()) {
                        Some(n) => format!("{} <{addr}>", n.replace(['"', ','], "")),
                        None => addr.to_string(),
                    })
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
    };
    let parsed = mailparse::parse_full(raw)?;
    let html = match (parsed.body.html, parsed.body.text) {
        (Some(h), _) => body_of(&h),
        (None, Some(t)) => t
            .replace("\r\n", "\n")
            .split('\n')
            .map(|l| {
                if l.trim().is_empty() {
                    "<div><br></div>".to_string()
                } else {
                    format!("<div>{}</div>", escape_html(l))
                }
            })
            .collect(),
        _ => String::new(),
    };
    let ids = |v: Option<TextList<'_>>| -> Option<String> {
        let s = v?
            .iter()
            .map(|i| format!("<{}>", i.trim().trim_matches(|c| c == '<' || c == '>')))
            .collect::<Vec<_>>()
            .join(" ");
        (!s.is_empty()).then_some(s)
    };
    Ok(ComposeInit {
        mode: ComposeMode::Draft,
        account_id: account_id.to_string(),
        to: list(msg.to()),
        cc: list(msg.cc()),
        bcc: list(msg.bcc()),
        subject: msg.subject().unwrap_or_default().to_string(),
        html,
        in_reply_to: ids(msg.in_reply_to()),
        references: ids(msg.references()),
        source_message_id: None,
        forward_attachments: vec![],
        forward_selected: vec![],
        attachments: vec![],
        replied: false,
        draft_id: msg
            .message_id()
            .map(|i| format!("<{i}>"))
            .unwrap_or_default(),
        on_server: true,
        sign: false,
        encrypt: false,
    })
}

/// What is inside <body> (a draft is a whole page; the editor wants the content).
fn body_of(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let start = lower
        .find("<body")
        .and_then(|i| lower[i..].find('>').map(|j| i + j + 1))
        .unwrap_or(0);
    let end = lower
        .rfind("</body>")
        .filter(|e| *e >= start)
        .unwrap_or(html.len());
    html[start..end].trim().to_string()
}

fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "attachment".into()
    } else {
        s
    }
}

fn unique(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let mut p = dir.join(name);
    let mut n = 2;
    while p.exists() {
        let (stem, ext) = name
            .rsplit_once('.')
            .map(|(a, b)| (a.to_string(), format!(".{b}")))
            .unwrap_or((name.to_string(), String::new()));
        p = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    p
}

/// Attachment copies of drafts opened more than a week ago (not those of a draft
/// that still waits for the server).
pub fn clean_files(app: &AppHandle) {
    let Ok(dir) = app.path().app_cache_dir().map(|d| d.join("draft-files")) else {
        return;
    };
    let Ok(list) = std::fs::read_dir(&dir) else {
        return;
    };
    let waiting: Vec<String> = app
        .state::<AppState>()
        .db
        .drafts_waiting()
        .unwrap_or_default()
        .into_iter()
        .map(|(_, json, ..)| json)
        .collect();
    let week = std::time::SystemTime::now() - Duration::from_secs(7 * 24 * 3600);
    for e in list.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if waiting.iter().any(|j| j.contains(&name)) {
            continue;
        }
        if e.metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < week)
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_reads_back() {
        let account: Account = serde_json::from_value(json!({
            "id": "a1", "email": "me@example.test", "name": "Me", "displayName": "Me", "color": "#000",
            "imap": { "host": "h", "port": 993, "security": "ssl", "username": "u" },
            "smtp": { "host": "h", "port": 465, "security": "ssl", "username": "u" }
        }))
        .unwrap();
        let raw = smtp::build_draft(
            &account,
            smtp::Outgoing {
                to: "Іван Петренко <ivan@example.test>, ann@",
                cc: "",
                bcc: "boss@example.test",
                subject: "Чернетка",
                html: "<div>Привіт</div><div><br></div><div>Second</div>",
                in_reply_to: Some("<orig@x>"),
                references: Some("<root@x> <orig@x>"),
                attachments: vec![smtp::OutAttachment {
                    name: "a.txt".into(),
                    content_type: "text/plain".into(),
                    data: b"hello".to_vec(),
                }],
            },
            "<draft1@example.test>",
        )
        .unwrap();
        let init = from_raw(&raw, "a1").unwrap();
        assert_eq!(init.draft_id, "<draft1@example.test>");
        assert_eq!(init.subject, "Чернетка");
        assert_eq!(init.bcc, "boss@example.test");
        // Half-typed recipients survive as typed.
        assert!(
            init.to.contains("ivan@example.test") && init.to.contains("ann@"),
            "{}",
            init.to
        );
        assert_eq!(init.in_reply_to.as_deref(), Some("<orig@x>"));
        assert_eq!(init.references.as_deref(), Some("<root@x> <orig@x>"));
        assert!(
            init.html.starts_with("<div>Привіт</div>") && !init.html.contains("<body"),
            "{}",
            init.html
        );
        assert_eq!(
            mailparse::parse_full(&raw).unwrap().body.attachments.len(),
            1
        );
        // A plain draft with no recipients at all.
        let raw = smtp::build_draft(
            &account,
            smtp::Outgoing {
                to: "",
                cc: "",
                bcc: "",
                subject: "",
                html: "<div>x</div>",
                in_reply_to: None,
                references: None,
                attachments: vec![],
            },
            "<d2@example.test>",
        )
        .unwrap();
        assert_eq!(from_raw(&raw, "a1").unwrap().to, "");
    }

    #[test]
    fn names_and_bodies() {
        assert_eq!(safe_name("a/b:c?.pdf"), "a_b_c_.pdf");
        assert_eq!(safe_name("..."), "attachment");
        assert_eq!(
            body_of("<html><body class=x>\n<p>Hi</p>\n</body></html>"),
            "<p>Hi</p>"
        );
        assert_eq!(body_of("<p>No page</p>"), "<p>No page</p>");
    }
}
