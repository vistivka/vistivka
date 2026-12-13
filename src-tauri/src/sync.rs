//! Background synchronisation: folder lists, new messages, flags, deletions.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::Result;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::{FolderRow, NewMessage};
use crate::imap::{self, Conn, RawFolder};
use crate::models::{Account, DataChanged, SyncStatus};
use crate::{imap_op, mailparse, tray, utf7, AppState};

const CHUNK: usize = 50;

pub fn emit_changed(app: &AppHandle, account_id: Option<&str>, folders: bool, messages: bool) {
    let _ = app.emit(
        "data-changed",
        DataChanged {
            account_id: account_id.map(str::to_string),
            folders,
            messages,
        },
    );
}

fn set_status(app: &AppHandle, account_id: &str, state: &'static str, error: Option<String>) {
    let st = app.state::<AppState>();
    let status = {
        let mut map = st.status.lock().unwrap();
        let prev_last = map.get(account_id).and_then(|s| s.last_sync);
        let s = SyncStatus {
            account_id: account_id.to_string(),
            state,
            error,
            last_sync: if state == "idle" {
                Some(chrono::Utc::now().timestamp_millis())
            } else {
                prev_last
            },
        };
        map.insert(account_id.to_string(), s.clone());
        s
    };
    let _ = app.emit("sync-status", status);
}

pub fn spawn_scheduler(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(800)).await;
        loop {
            sync_all(&app).await;
            let st = app.state::<AppState>();
            let minutes = st.store.settings().sync_interval_min.clamp(1, 240);
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(minutes as u64 * 60)) => {}
                _ = st.sync_wake.notified() => {}
            }
        }
    });
}

pub async fn sync_all(app: &AppHandle) {
    let accounts: Vec<Account> = app
        .state::<AppState>()
        .store
        .accounts()
        .into_iter()
        .filter(|a| a.enabled)
        .collect();
    let syncs = futures::future::join_all(accounts.iter().map(|a| sync_account(app, a)));
    futures::future::join3(syncs, crate::outbox::flush(app), crate::drafts::flush(app)).await;
    update_unread_badge(app);
}

pub fn update_unread_badge(app: &AppHandle) {
    let n = app.state::<AppState>().db.total_inbox_unseen().unwrap_or(0);
    tray::set_unread(app, n);
}

pub async fn sync_account(app: &AppHandle, acc: &Account) {
    let st = app.state::<AppState>();
    let auth = match st.auth(acc) {
        Ok(a) => a,
        Err(e) => {
            set_status(app, &acc.id, "error", Some(format!("{e:#}")));
            return;
        }
    };
    let conns = st.pool.get(&acc.id, &acc.imap, auth);
    // Another sync of this account is running: let it finish.
    let Ok(mut conn) = conns.bg.try_lock() else {
        return;
    };
    set_status(app, &acc.id, "syncing", None);

    let result: Result<()> = async {
        refresh_folders(app, acc, &mut conn).await?;
        let inbox = st
            .db
            .folder_by_role(&acc.id, "inbox")?
            .unwrap_or_else(|| "INBOX".into());
        let fresh = sync_folder_with(app, acc, &mut conn, &inbox).await?;
        let fresh = divert_blocked(app, acc, &mut conn, &inbox, fresh).await?;
        notify_new(app, acc, &inbox, &fresh);
        let mut done = vec![inbox.clone()];
        let active = st.active_folder.lock().unwrap().clone();
        if let Some((aid, path)) = active {
            if aid == acc.id && path != inbox {
                let fresh = sync_folder_with(app, acc, &mut conn, &path).await?;
                notify_new(app, acc, &path, &fresh);
                done.push(path);
            }
        }
        sync_watched(app, acc, &mut conn, &done).await;
        crate::offline::prefetch(app, acc, &mut conn).await;
        Ok(())
    }
    .await;

    match result {
        Ok(()) => set_status(app, &acc.id, "idle", None),
        Err(e) => {
            log::warn!("sync {} failed: {e:#}", acc.email);
            set_status(app, &acc.id, "error", Some(format!("{e:#}")));
        }
    }
    // Counts may have changed (read elsewhere, first sync of a new mailbox).
    update_unread_badge(app);
}

/// Fetch what's new in the inbox right now (the server announced a change over
/// IDLE). Bursts of announcements collapse into one run: a run that is already
/// waiting for the connection covers them all.
pub async fn sync_inbox(app: &AppHandle, account_id: &str) {
    static QUEUED: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
        std::sync::OnceLock::new();
    let queued = QUEUED.get_or_init(Default::default);
    if !queued.lock().unwrap().insert(account_id.to_string()) {
        return;
    }
    let st = app.state::<AppState>();
    let run = || async {
        let acc = st.store.account(account_id)?;
        let conns = st.pool.get(&acc.id, &acc.imap, st.auth(&acc)?);
        let mut conn = conns.bg.lock().await;
        // Changes announced from here on need a run of their own.
        queued.lock().unwrap().remove(account_id);
        let inbox = st
            .db
            .folder_by_role(&acc.id, "inbox")?
            .unwrap_or_else(|| "INBOX".into());
        let fresh = sync_folder_with(app, &acc, &mut conn, &inbox).await?;
        let fresh = divert_blocked(app, &acc, &mut conn, &inbox, fresh).await?;
        notify_new(app, &acc, &inbox, &fresh);
        // Read or deleted elsewhere also changes the unread count.
        update_unread_badge(app);
        Ok::<_, anyhow::Error>(())
    };
    // After a network drop the sync connection may be dead too; a failed
    // operation resets it, so one more try runs on a fresh one.
    let result = match run().await {
        Err(e) => {
            log::info!("inbox sync {account_id}: {e:#}; retrying");
            run().await
        }
        ok => ok,
    };
    queued.lock().unwrap().remove(account_id);
    match result {
        Ok(()) => set_status(app, account_id, "idle", None),
        Err(e) => log::warn!("inbox sync {account_id} failed: {e:#}"),
    }
}

/// Sync a single folder on the background connection (waits for it).
pub async fn sync_one_folder(app: &AppHandle, acc: &Account, path: &str) -> Result<()> {
    let st = app.state::<AppState>();
    let conns = st.pool.get(&acc.id, &acc.imap, st.auth(acc)?);
    let mut conn = conns.bg.lock().await;
    let fresh = sync_folder_with(app, acc, &mut conn, path).await?;
    notify_new(app, acc, path, &fresh);
    Ok(())
}

/// Folders a notification rule covers are checked with every sync, besides
/// the inbox and the open folder (`done`). One that fails is skipped.
async fn sync_watched(app: &AppHandle, acc: &Account, conn: &mut Conn, done: &[String]) {
    let st = app.state::<AppState>();
    let watched = crate::relay::watched(&st.store.settings(), &acc.id);
    if watched.is_empty() {
        return;
    }
    let present: HashSet<String> = st
        .db
        .folders()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| f.account_id == acc.id && f.selectable)
        .map(|f| f.path)
        .collect();
    for path in watched
        .iter()
        .filter(|p| present.contains(*p) && !done.contains(p))
    {
        match sync_folder_with(app, acc, conn, path).await {
            Ok(fresh) => notify_new(app, acc, path, &fresh),
            Err(e) => log::info!("watched folder {path} of {}: {e:#}", acc.email),
        }
    }
}

// ---- folders ---------------------------------------------------------------

fn role_order(role: &str) -> u32 {
    match role {
        "inbox" => 0,
        "sent" => 1,
        "drafts" => 2,
        "archive" => 3,
        "junk" => 4,
        "trash" => 5,
        "all" => 6,
        "important" => 7,
        "flagged" => 8,
        _ => 50,
    }
}

fn role_by_name(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    let n = n.trim();
    let is = |list: &[&str]| list.contains(&n);
    if is(&[
        "sent",
        "sent items",
        "sent messages",
        "sent mail",
        "отправленные",
        "надіслані",
        "відправлені",
    ]) {
        Some("sent")
    } else if is(&["drafts", "draft", "черновики", "чернетки"]) {
        Some("drafts")
    } else if is(&[
        "trash",
        "deleted",
        "deleted items",
        "deleted messages",
        "bin",
        "корзина",
        "кошик",
        "удаленные",
        "удалённые",
        "видалені",
    ]) {
        Some("trash")
    } else if is(&[
        "junk",
        "spam",
        "junk e-mail",
        "junk email",
        "bulk mail",
        "спам",
    ]) {
        Some("junk")
    } else if is(&["archive", "archives", "архив", "архів"]) {
        Some("archive")
    } else {
        None
    }
}

pub fn build_folder_rows(raw: &[RawFolder]) -> Vec<FolderRow> {
    let noselect: HashSet<&str> = raw
        .iter()
        .filter(|f| f.noselect)
        .map(|f| f.path.as_str())
        .collect();
    let mut used_roles: HashSet<&'static str> = raw
        .iter()
        .filter(|f| !f.noselect)
        .filter_map(|f| f.role)
        .collect();

    struct Tmp {
        path: String,
        name: String,
        role: Option<&'static str>,
        depth: u32,
        sort_key: String,
    }
    let mut tmp: Vec<Tmp> = Vec::new();
    for f in raw.iter().filter(|f| !f.noselect) {
        let delim = f.delimiter.as_deref().filter(|d| !d.is_empty());
        let segments: Vec<&str> = match delim {
            Some(d) => f.path.split(d).collect(),
            None => vec![f.path.as_str()],
        };
        // Servers with an "INBOX." namespace: treat INBOX children as top level.
        let inbox_ns = segments.len() > 1 && segments[0].eq_ignore_ascii_case("INBOX");
        let mut depth = 0u32;
        for i in 1..segments.len() {
            if inbox_ns && i == 1 {
                continue;
            }
            let ancestor = segments[..i].join(delim.unwrap_or(""));
            if !noselect.contains(ancestor.as_str()) && raw.iter().any(|r| r.path == ancestor) {
                depth += 1;
            }
        }
        let decoded: Vec<String> = segments.iter().map(|s| utf7::decode(s)).collect();
        let name = decoded.last().cloned().unwrap_or_default();
        let mut role = f.role;
        if role.is_none() && depth == 0 {
            if let Some(r) = role_by_name(&name) {
                if used_roles.insert(r) {
                    role = Some(r);
                }
            }
        }
        if role.is_some() {
            depth = 0;
        }
        let start = if inbox_ns { 1 } else { 0 };
        tmp.push(Tmp {
            path: f.path.clone(),
            name,
            role,
            depth,
            sort_key: decoded[start..].join("\u{1}").to_lowercase(),
        });
    }
    tmp.sort_by(|a, b| {
        let ra = a.role.map(role_order).unwrap_or(100);
        let rb = b.role.map(role_order).unwrap_or(100);
        ra.cmp(&rb).then_with(|| a.sort_key.cmp(&b.sort_key))
    });
    tmp.into_iter()
        .enumerate()
        .map(|(i, t)| FolderRow {
            path: t.path,
            name: t.name,
            role: t.role.map(str::to_string),
            selectable: true,
            depth: t.depth,
            sort: i as u32,
            unseen: None,
            total: None,
        })
        .collect()
}

async fn refresh_folders(app: &AppHandle, acc: &Account, conn: &mut Conn) -> Result<()> {
    let raw = imap_op!(conn, conn.list_folders())?;
    let mut rows = build_folder_rows(&raw);
    for row in rows.iter_mut() {
        if let Ok(Ok((total, unseen))) =
            tokio::time::timeout(Duration::from_secs(20), conn.status(&row.path)).await
        {
            row.total = Some(total);
            row.unseen = Some(unseen);
        }
    }
    app.state::<AppState>().db.replace_folders(&acc.id, &rows)?;
    emit_changed(app, Some(&acc.id), true, false);
    Ok(())
}

// ---- messages --------------------------------------------------------------

fn store_fetched(
    app: &AppHandle,
    acc: &Account,
    path: &str,
    fetched: Vec<imap::HeaderFetch>,
) -> Result<Vec<NewMessage>> {
    let msgs: Vec<NewMessage> = fetched
        .iter()
        .filter(|h| !h.deleted)
        .map(mailparse::parse_header_fetch)
        .collect();
    app.state::<AppState>()
        .db
        .insert_messages(&acc.id, path, &msgs)?;
    Ok(msgs)
}

/// Returns the messages that arrived since the last check (none on the first one).
pub async fn sync_folder_with(
    app: &AppHandle,
    acc: &Account,
    conn: &mut Conn,
    path: &str,
) -> Result<Vec<NewMessage>> {
    let st = app.state::<AppState>();
    let db = &st.db;
    let initial = st.store.settings().initial_sync_count.clamp(50, 5000);

    let info = imap_op!(conn, conn.select(path))?;
    let mut bounds = db.uid_bounds(&acc.id, path)?;
    let cached_validity = db.uidvalidity(&acc.id, path)?;
    if cached_validity.is_some()
        && info.uid_validity.is_some()
        && cached_validity != info.uid_validity
    {
        db.clear_folder(&acc.id, path)?;
        bounds = None;
    }
    if info.exists == 0 {
        db.clear_folder(&acc.id, path)?;
        db.set_folder_state(&acc.id, path, info.uid_validity, 0, 0)?;
        emit_changed(app, Some(&acc.id), true, true);
        return Ok(vec![]);
    }

    let mut fresh = Vec::new();
    match bounds {
        None => {
            // First sync: newest `initial` messages, newest chunk first.
            let lowest = info.exists.saturating_sub(initial - 1).max(1);
            let mut hi = info.exists;
            loop {
                let lo = hi.saturating_sub(CHUNK as u32 - 1).max(lowest);
                let fetched =
                    imap_op!(conn, conn.fetch_headers(path, &format!("{lo}:{hi}"), false))?;
                store_fetched(app, acc, path, fetched)?;
                emit_changed(app, Some(&acc.id), false, true);
                if lo <= lowest {
                    break;
                }
                hi = lo - 1;
            }
        }
        Some((min, max)) => {
            if info.uid_next.is_none_or(|n| n > max + 1) {
                let mut uids =
                    imap_op!(conn, conn.uid_search(path, &format!("UID {}:*", max + 1)))?;
                uids.retain(|u| *u > max);
                for chunk in uids.rchunks(CHUNK) {
                    let fetched =
                        imap_op!(conn, conn.fetch_headers(path, &imap::uid_set(chunk), true))?;
                    fresh.extend(store_fetched(app, acc, path, fetched)?);
                    emit_changed(app, Some(&acc.id), false, true);
                }
            }
            // Flags and deletions inside the cached window.
            let server = imap_op!(conn, conn.fetch_flags(path, &format!("{min}:{max}")))?;
            let on_server: HashSet<u32> = server.iter().map(|f| f.0).collect();
            let gone: Vec<u32> = db
                .cached_uids(&acc.id, path)?
                .into_iter()
                .map(|c| c.0)
                .filter(|u| *u >= min && *u <= max && !on_server.contains(u))
                .collect();
            let mut changed = db.update_flags(&acc.id, path, &server)?;
            if !gone.is_empty() {
                db.delete_uids(&acc.id, path, &gone)?;
                changed = true;
            }
            if changed {
                emit_changed(app, Some(&acc.id), false, true);
            }
        }
    }

    let unseen = imap_op!(conn, conn.count_unseen(path)).unwrap_or(0);
    db.set_folder_state(&acc.id, path, info.uid_validity, info.exists, unseen)?;
    emit_changed(app, Some(&acc.id), true, true);
    Ok(fresh)
}

/// Fetch up to `count` messages older than the oldest cached one.
pub async fn load_older(app: &AppHandle, acc: &Account, path: &str, count: usize) -> Result<usize> {
    let st = app.state::<AppState>();
    let conns = st.pool.get(&acc.id, &acc.imap, st.auth(acc)?);
    let mut conn = conns.bg.lock().await;
    let Some((min, _)) = st.db.uid_bounds(&acc.id, path)? else {
        sync_folder_with(app, acc, &mut conn, path).await?;
        return Ok(0);
    };
    if min <= 1 {
        return Ok(0);
    }
    let mut uids = imap_op!(conn, conn.uid_search(path, &format!("UID 1:{}", min - 1)))?;
    uids.retain(|u| *u < min);
    let start = uids.len().saturating_sub(count);
    let wanted = &uids[start..];
    for chunk in wanted.rchunks(CHUNK) {
        let fetched = imap_op!(conn, conn.fetch_headers(path, &imap::uid_set(chunk), true))?;
        store_fetched(app, acc, path, fetched)?;
        emit_changed(app, Some(&acc.id), false, true);
    }
    Ok(wanted.len())
}

/// Whether mail from `address` is on the block list: the address itself, or
/// its domain ("@example.com" also covers "mail.example.com").
pub fn is_blocked(address: &str, list: &[String]) -> bool {
    let address = address.trim().to_lowercase();
    let Some((_, domain)) = address.rsplit_once('@') else {
        return false;
    };
    list.iter().any(|e| match e.strip_prefix('@') {
        Some(d) => {
            domain == d
                || domain
                    .strip_suffix(d)
                    .is_some_and(|rest| rest.ends_with('.'))
        }
        None => *e == address,
    })
}

/// New inbox mail from blocked senders goes straight to Spam, on the server
/// too, and makes no notification. Returns the rest.
async fn divert_blocked(
    app: &AppHandle,
    acc: &Account,
    conn: &mut Conn,
    inbox: &str,
    fresh: Vec<NewMessage>,
) -> Result<Vec<NewMessage>> {
    let st = app.state::<AppState>();
    let list = st.store.settings().blocked_senders;
    if list.is_empty() || fresh.is_empty() {
        return Ok(fresh);
    }
    let (blocked, keep): (Vec<_>, Vec<_>) = fresh
        .into_iter()
        .partition(|m| is_blocked(&m.from.address, &list));
    if blocked.is_empty() {
        return Ok(keep);
    }
    // No Spam folder: they stay where they are, but still make no sound.
    let Some(junk) = st.db.folder_by_role(&acc.id, "junk")? else {
        return Ok(keep);
    };
    let uids: Vec<u32> = blocked.iter().map(|m| m.uid).collect();
    let set = imap::uid_set(&uids);
    imap_op!(conn, conn.move_uids(inbox, &set, &junk))?;
    st.db.delete_uids(&acc.id, inbox, &uids)?;
    let unseen = blocked.iter().filter(|m| !m.seen).count() as i64;
    if unseen > 0 {
        st.db.adjust_unseen(&acc.id, inbox, -unseen)?;
        st.db.adjust_unseen(&acc.id, &junk, unseen)?;
    }
    log::info!(
        "{}: {} message(s) from blocked senders moved to {junk}",
        acc.email,
        uids.len()
    );
    emit_changed(app, Some(&acc.id), true, true);
    Ok(keep)
}

/// New mail in `folder`: the unread badge, then notifications.
fn notify_new(app: &AppHandle, acc: &Account, folder: &str, fresh: &[NewMessage]) {
    if fresh.iter().any(|m| !m.seen) {
        update_unread_badge(app);
    }
    crate::relay::new_mail(app, acc, folder, fresh);
    crate::ai::on_new_mail(app, acc, folder, fresh);
    crate::mcp::mail_arrived(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rf(path: &str, noselect: bool, role: Option<&'static str>) -> RawFolder {
        RawFolder {
            path: path.into(),
            delimiter: Some("/".into()),
            noselect,
            role,
        }
    }

    #[test]
    fn gmail_tree_is_flattened_and_ordered() {
        let raw = vec![
            rf("INBOX", false, Some("inbox")),
            rf("[Gmail]", true, None),
            rf("[Gmail]/&BCEEPwQwBDw-", false, Some("junk")),
            rf("[Gmail]/All Mail", false, Some("all")),
            rf("[Gmail]/Sent Mail", false, Some("sent")),
            rf("Work", false, None),
            rf("Work/Projects", false, None),
        ];
        let rows = build_folder_rows(&raw);
        let names: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.depth)).collect();
        assert_eq!(
            names,
            vec![
                ("INBOX", 0),
                ("Sent Mail", 0),
                ("Спам", 0),
                ("All Mail", 0),
                ("Work", 0),
                ("Projects", 1)
            ]
        );
    }

    #[test]
    fn block_list_matches_address_and_domain() {
        let list = vec!["spam@example.com".to_string(), "@junk.test".to_string()];
        assert!(is_blocked("Spam@Example.com", &list));
        assert!(!is_blocked("other@example.com", &list));
        assert!(is_blocked("a@junk.test", &list));
        assert!(is_blocked("a@mail.junk.test", &list));
        assert!(!is_blocked("a@notjunk.test", &list));
        assert!(!is_blocked("no-at-sign", &list));
    }

    #[test]
    fn roles_detected_by_name() {
        let raw = vec![
            rf("INBOX", false, Some("inbox")),
            rf("Sent", false, None),
            rf("Корзина", false, None),
        ];
        let rows = build_folder_rows(&raw);
        assert_eq!(rows[1].role.as_deref(), Some("sent"));
    }
}
