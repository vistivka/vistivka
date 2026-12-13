//! Search on the server: the whole mailbox history, not only what is cached.
//! Gmail searches "All Mail" with Gmail's own syntax; other servers are asked
//! folder by folder. Messages found outside the cached window are loaded (their
//! headers) and kept apart from it, so syncing goes on as before.

use std::time::Duration;

use anyhow::Result;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::commands::with_fg_retry;
use crate::models::*;
use crate::{imap, mailparse, AppState};

/// One folder's search (a big mailbox on a slow server takes a while).
const FOLDER_WAIT: Duration = Duration::from_secs(60);
/// The newest found messages loaded per folder.
pub const PER_FOLDER: usize = 100;
/// Words longer than this are cut (a literal sent at once may be at most 4096 bytes).
const MAX_QUERY: usize = 500;

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServerFound {
    pub messages: Vec<MessageSummary>,
    /// Some folder had more matches than were loaded.
    pub truncated: bool,
    /// Mailboxes that could not be searched (no connection, server error).
    pub failed: Vec<SearchFailure>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SearchFailure {
    pub account_id: String,
    pub email: String,
    pub error: String,
    /// No connection at all (rather than a server that said no).
    pub offline: bool,
}

#[tauri::command]
pub async fn search_server(
    app: AppHandle,
    state: State<'_, AppState>,
    query: String,
) -> Result<ServerFound, String> {
    let accounts: Vec<Account> = state
        .store
        .accounts()
        .into_iter()
        .filter(|a| a.enabled)
        .collect();
    search(&app, &state, &query, &accounts, &[])
        .await
        .map_err(|e| format!("{e:#}"))
}

/// Cached messages by id (what a server search found, with today's flags).
#[tauri::command]
pub fn messages_by_ids(
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> Result<Vec<MessageSummary>, String> {
    state.db.summaries(&ids).map_err(|e| format!("{e:#}"))
}

/// Every word of `query` in these mailboxes (all at once), newest first; only in
/// these (account, folder) when some are given.
pub async fn search(
    app: &AppHandle,
    st: &AppState,
    query: &str,
    accounts: &[Account],
    only: &[(String, String)],
) -> Result<ServerFound> {
    let mut q = query.trim().to_string();
    if q.len() > MAX_QUERY {
        let mut cut = MAX_QUERY;
        while !q.is_char_boundary(cut) {
            cut -= 1;
        }
        q.truncate(cut);
    }
    if q.is_empty() {
        return Ok(ServerFound::default());
    }
    let runs = accounts
        .iter()
        .filter(|a| only.is_empty() || only.iter().any(|(id, _)| *id == a.id))
        .map(|a| search_account(app, st, a, &q, only));
    let mut out = ServerFound::default();
    let mut found = Vec::new();
    for r in futures::future::join_all(runs).await {
        match r {
            Ok((msgs, truncated)) => {
                found.extend(msgs);
                out.truncated |= truncated;
            }
            Err(f) => out.failed.push(f),
        }
    }
    out.messages = st.db.prefer_copies(found)?;
    Ok(out)
}

async fn search_account(
    app: &AppHandle,
    st: &AppState,
    acc: &Account,
    q: &str,
    only: &[(String, String)],
) -> std::result::Result<(Vec<MessageSummary>, bool), SearchFailure> {
    let fail = |e: anyhow::Error| SearchFailure {
        account_id: acc.id.clone(),
        email: acc.email.clone(),
        offline: crate::net::is_offline(&e),
        error: format!("{e:#}"),
    };
    let gmail = with_fg_retry(st, &acc.id, FOLDER_WAIT, |c| Box::pin(c.is_gmail()))
        .await
        .map_err(fail)?;
    let folders: Vec<Folder> = st
        .db
        .folders()
        .map_err(fail)?
        .into_iter()
        .filter(|f| f.account_id == acc.id && f.selectable)
        .collect();
    let all = folders.iter().find(|f| f.role.as_deref() == Some("all"));
    let paths: Vec<String> = match (gmail, all) {
        _ if !only.is_empty() => only
            .iter()
            .filter(|(id, _)| *id == acc.id)
            .map(|(_, p)| p.clone())
            .collect(),
        // Gmail: one search over all the mail (Trash and Spam aside, as in Gmail).
        (true, Some(all)) => vec![all.path.clone()],
        _ => folders
            .iter()
            .filter(|f| !matches!(f.role.as_deref(), Some("all" | "flagged" | "important")))
            .map(|f| f.path.clone())
            .collect(),
    };
    let mut found = Vec::new();
    let mut truncated = false;
    for path in paths {
        let mut uids = with_fg_retry(st, &acc.id, FOLDER_WAIT, |c| {
            let (p, query) = (path.clone(), q.to_string());
            Box::pin(async move { c.search_text(&p, &query).await })
        })
        .await
        .map_err(fail)?;
        if uids.is_empty() {
            continue;
        }
        uids.sort_unstable_by(|a, b| b.cmp(a));
        truncated |= uids.len() > PER_FOLDER;
        uids.truncate(PER_FOLDER);
        load_missing(app, st, acc, &path, &uids)
            .await
            .map_err(fail)?;
        found.extend(st.db.by_uids(&acc.id, &path, &uids).map_err(fail)?);
    }
    Ok((found, truncated))
}

/// Headers of the found messages that are not cached yet.
async fn load_missing(
    app: &AppHandle,
    st: &AppState,
    acc: &Account,
    path: &str,
    uids: &[u32],
) -> Result<()> {
    let cached: std::collections::HashSet<u32> = st
        .db
        .by_uids(&acc.id, path, uids)?
        .into_iter()
        .map(|m| m.uid)
        .collect();
    let missing: Vec<u32> = uids
        .iter()
        .copied()
        .filter(|u| !cached.contains(u))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let set = imap::uid_set(&missing);
    let fetched = with_fg_retry(st, &acc.id, FOLDER_WAIT, |c| {
        let (p, set) = (path.to_string(), set.clone());
        Box::pin(async move { c.fetch_headers(&p, &set, true).await })
    })
    .await?;
    let msgs: Vec<_> = fetched
        .iter()
        .filter(|h| !h.deleted)
        .map(mailparse::parse_header_fetch)
        .collect();
    app.state::<AppState>()
        .db
        .insert_found(&acc.id, path, &msgs)?;
    Ok(())
}
