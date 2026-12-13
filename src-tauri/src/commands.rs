//! Tauri commands invoked by the frontend.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::db::Location;
use crate::mailparse::{self, escape_html};
use crate::models::*;
use crate::sync::{self, emit_changed};
use crate::{autoconfig, i18n, idle, imap, imap_op, oauth, outbox, smtp, tray, AppState};

type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

// ---- misc ------------------------------------------------------------------

#[tauri::command]
pub fn platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

#[tauri::command]
pub fn set_ui_language(app: AppHandle, state: State<'_, AppState>, lang: String) {
    *state.lang.write().unwrap() = lang;
    tray::rebuild_menu(&app);
}

#[tauri::command]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> CmdResult<()> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("unsupported link".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>) -> Settings {
    state.store.settings()
}

#[tauri::command]
pub fn settings_set(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> CmdResult<()> {
    let old = state.store.settings();
    state.store.set_settings(settings.clone()).map_err(err)?;
    // Tokens of channels and AI connections that are gone go with them.
    for c in old
        .channels
        .iter()
        .filter(|c| !settings.channels.iter().any(|n| n.id == c.id))
    {
        let _ = state
            .store
            .set_secret(&crate::relay::channel_key(&c.id), "");
    }
    for a in old
        .ai
        .iter()
        .filter(|a| !settings.ai.iter().any(|n| n.id == a.id))
    {
        let _ = state.store.set_secret(&crate::relay::ai_key(&a.id), "");
    }
    crate::ai::labels_removed(&state, &old, &settings);
    let _ = app.emit("settings-changed", settings.clone());
    if old.sync_interval_min != settings.sync_interval_min {
        state.sync_wake.notify_one();
    }
    if old.push_mail != settings.push_mail {
        idle::reconcile(&app);
    }
    if old.tray_animation != settings.tray_animation {
        sync::update_unread_badge(&app);
    }
    crate::mcp::settings_changed(&app, &old.mcp, &settings.mcp);
    crate::mcp::apply(&app);
    Ok(())
}

/// A sample notification, so the user can see what they look like.
#[tauri::command]
pub fn notify_test(app: AppHandle, state: State<'_, AppState>) {
    let lang = state.lang();
    crate::notify::show(&app, "Vistivka", i18n::t(&lang, "notifyTest"));
}

// ---- accounts --------------------------------------------------------------

#[tauri::command]
pub fn accounts_list(state: State<'_, AppState>) -> Vec<Account> {
    state.store.accounts()
}

#[tauri::command]
pub async fn account_save(
    app: AppHandle,
    state: State<'_, AppState>,
    mut input: AccountInput,
) -> CmdResult<Account> {
    let flow = input.oauth_flow.take();
    if input.oauth.is_some() {
        // With browser sign-in the stored secret is the refresh token, never a typed
        // password. A sign-in already used by an earlier save is gone: keep what is stored.
        input.password = flow
            .as_ref()
            .and_then(|f| state.oauth.done(f).ok())
            .map(|d| d.refresh)
            .unwrap_or_default();
    }
    let account = state.store.save_account(input).map_err(err)?;
    if let Some(f) = flow {
        state.oauth.remove(&f);
    }
    state.pool.remove(&account.id);
    idle::restart(&app, &account.id);
    emit_changed(&app, Some(&account.id), true, true);
    let (a, acc) = (app.clone(), account.clone());
    tauri::async_runtime::spawn(async move { sync::sync_account(&a, &acc).await });
    Ok(account)
}

#[tauri::command]
pub fn account_delete(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.store.delete_account(&id).map_err(err)?;
    state.db.delete_account(&id).map_err(err)?;
    state.pool.remove(&id);
    state.idle.stop(&id);
    state.status.lock().unwrap().remove(&id);
    emit_changed(&app, Some(&id), true, true);
    sync::update_unread_badge(&app);
    compact_later(&app);
    Ok(())
}

/// Give the room of deleted mail back to the disk, without holding up the caller.
fn compact_later(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = app.state::<AppState>().db.compact() {
            log::warn!("compact: {e:#}");
        }
    });
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheSize {
    bytes: i64,
    messages: i64,
}

/// How much an account's downloaded mail takes on this computer.
#[tauri::command]
pub async fn account_cache_size(app: AppHandle, id: String) -> CmdResult<CacheSize> {
    tauri::async_runtime::spawn_blocking(move || app.state::<AppState>().db.account_size(&id))
        .await
        .map_err(|e| e.to_string())?
        .map(|(bytes, messages)| CacheSize { bytes, messages })
        .map_err(err)
}

/// Drop an account's downloaded mail (not its Outbox) and download it again.
#[tauri::command]
pub async fn account_clear_cache(app: AppHandle, id: String) -> CmdResult<()> {
    let st = app.state::<AppState>();
    let account = st.store.account(&id).map_err(err)?;
    st.idle.stop(&id);
    {
        // A background sync of the account finishes first and waits meanwhile.
        let conns = st
            .auth(&account)
            .ok()
            .map(|auth| st.pool.get(&id, &account.imap, auth));
        let _sync = match &conns {
            Some(c) => Some(c.bg.lock().await),
            None => None,
        };
        st.db.clear_account_cache(&id).map_err(err)?;
    }
    st.status.lock().unwrap().remove(&id);
    emit_changed(&app, Some(&id), true, true);
    sync::update_unread_badge(&app);
    let h = app.clone();
    tauri::async_runtime::spawn(async move {
        let c = h.clone();
        if let Ok(Err(e)) =
            tauri::async_runtime::spawn_blocking(move || c.state::<AppState>().db.compact()).await
        {
            log::warn!("compact: {e:#}");
        }
        sync::sync_account(&h, &account).await;
        idle::reconcile(&h);
    });
    Ok(())
}

/// Credentials for an account as the dialog has it: typed password, finished
/// browser sign-in, or whatever is stored.
fn input_auth(state: &AppState, input: &AccountInput) -> Result<oauth::Auth> {
    let id = input.id.clone().unwrap_or_default();
    if let Some(p) = &input.oauth {
        let finished = input
            .oauth_flow
            .as_ref()
            .and_then(|f| state.oauth.done(f).ok());
        let refresh_token = match finished {
            Some(d) => d.refresh,
            None => state
                .store
                .accounts()
                .iter()
                .find(|a| a.id == id && a.oauth.as_deref() == Some(p))
                .and_then(|a| state.store.password(&a.id).ok())
                .ok_or_else(|| anyhow!("{}: sign in with the browser first", oauth::REAUTH))?,
        };
        let provider = oauth::provider(p, &state.store.settings())?;
        return Ok(oauth::Auth::OAuth(oauth::Source {
            provider,
            refresh_token,
        }));
    }
    if !input.password.is_empty() {
        return Ok(oauth::Auth::Password(input.password.clone()));
    }
    let stored = state
        .store
        .accounts()
        .into_iter()
        .find(|a| a.id == id && a.oauth.is_none());
    stored
        .and_then(|a| state.store.password(&a.id).ok())
        .map(oauth::Auth::Password)
        .ok_or_else(|| anyhow!("password required"))
}

#[tauri::command]
pub async fn account_test(state: State<'_, AppState>, input: AccountInput) -> CmdResult<()> {
    let auth = input_auth(&state, &input).map_err(err)?;
    let (i, s) = tokio::join!(
        imap::Conn::test(&input.imap, &auth),
        smtp::test(&input.smtp, &auth)
    );
    let mut errors = Vec::new();
    if let Err(e) = i {
        errors.push(format!("IMAP: {e:#}"));
    }
    if let Err(e) = s {
        errors.push(format!("SMTP: {e:#}"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[tauri::command]
pub async fn account_autoconfig(email: String) -> AutoConfig {
    autoconfig::discover(&email).await
}

// ---- browser sign-in (OAuth 2.0) ---------------------------------------------

/// Which browser sign-in an IMAP server supports, and whether it is ready to use.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthInfo {
    provider: Option<&'static str>,
    /// An OAuth client is set (in settings or built in).
    ready: bool,
    builtin: bool,
}

#[tauri::command]
pub fn oauth_info(state: State<'_, AppState>, imap_host: String) -> OAuthInfo {
    let provider = oauth::provider_for_host(&imap_host);
    OAuthInfo {
        provider,
        ready: provider.is_some_and(|p| oauth::provider(p, &state.store.settings()).is_ok()),
        builtin: provider.is_some_and(oauth::builtin_client),
    }
}

#[tauri::command]
pub async fn oauth_begin(
    app: AppHandle,
    provider: String,
    email: String,
) -> CmdResult<oauth::FlowStart> {
    oauth::begin(&app, &provider, &email).await.map_err(err)
}

#[tauri::command]
pub async fn oauth_complete(app: AppHandle, flow_id: String, input: String) -> oauth::FlowResult {
    oauth::complete(&app, &flow_id, &input).await
}

#[tauri::command]
pub fn oauth_cancel(state: State<'_, AppState>, flow_id: String) {
    state.oauth.remove(&flow_id);
}

#[tauri::command]
pub fn account_set_default(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<()> {
    state.store.set_default(&id).map_err(err)?;
    emit_changed(&app, None, true, false);
    Ok(())
}

/// Always (or no longer) load remote images from this sender in this account.
#[tauri::command]
pub fn account_trust_sender(
    state: State<'_, AppState>,
    account_id: String,
    address: String,
    trusted: bool,
) -> CmdResult<Account> {
    state
        .store
        .set_trusted_sender(&account_id, &address, trusted)
        .map_err(err)
}

#[tauri::command]
pub fn accounts_reorder(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CmdResult<()> {
    state.store.reorder(&ids).map_err(err)?;
    emit_changed(&app, None, true, false);
    Ok(())
}

// ---- lists -----------------------------------------------------------------

#[tauri::command]
pub fn folders_list(state: State<'_, AppState>) -> CmdResult<Vec<Folder>> {
    state.db.folders().map_err(err)
}

#[tauri::command]
pub fn messages_list(
    state: State<'_, AppState>,
    req: ListRequest,
) -> CmdResult<Vec<MessageSummary>> {
    state.db.list(&req).map_err(err)
}

#[tauri::command]
pub fn history(
    state: State<'_, AppState>,
    address: String,
    account_id: Option<String>,
) -> CmdResult<Vec<MessageSummary>> {
    state
        .db
        .history(&address, account_id.as_deref(), 150)
        .map_err(err)
}

#[tauri::command]
pub fn contacts_search(state: State<'_, AppState>, query: String) -> CmdResult<Vec<Contact>> {
    if query.trim().is_empty() {
        return Ok(vec![]);
    }
    // The address book first, then people from the mail.
    let file = state.store.config_file(crate::store::CONTACTS);
    let mut out = state.contacts.search(&file, &query, 8);
    for c in state.db.contacts(&query, 8).map_err(err)? {
        if out.len() >= 8 {
            break;
        }
        if !out
            .iter()
            .any(|o| o.address.eq_ignore_ascii_case(&c.address))
        {
            out.push(c);
        }
    }
    Ok(out)
}

#[tauri::command]
pub fn sync_status(state: State<'_, AppState>) -> Vec<SyncStatus> {
    state.status.lock().unwrap().values().cloned().collect()
}

// ---- sync ------------------------------------------------------------------

#[tauri::command]
pub fn sync_all(app: AppHandle) {
    app.state::<AppState>().store.ask_keychain_again();
    tauri::async_runtime::spawn(async move { sync::sync_all(&app).await });
}

/// Check one account now (from its menu in the sidebar).
#[tauri::command]
pub fn sync_account(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> CmdResult<()> {
    let account = state.store.account(&account_id).map_err(err)?;
    state.store.ask_keychain_again();
    tauri::async_runtime::spawn(async move { sync::sync_account(&app, &account).await });
    Ok(())
}

#[tauri::command]
pub fn sync_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    path: String,
) -> CmdResult<()> {
    *state.active_folder.lock().unwrap() = Some((account_id.clone(), path.clone()));
    let account = state.store.account(&account_id).map_err(err)?;
    tauri::async_runtime::spawn(async move {
        if let Err(e) = sync::sync_one_folder(&app, &account, &path).await {
            log::warn!("folder sync failed: {e:#}");
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn load_older(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    path: String,
) -> CmdResult<usize> {
    let account = state.store.account(&account_id).map_err(err)?;
    sync::load_older(&app, &account, &path, 200)
        .await
        .map_err(err)
}

// ---- message content -------------------------------------------------------

pub(crate) async fn fetch_raw(
    state: &AppState,
    account_id: &str,
    folder: &str,
    uid: u32,
) -> Result<Vec<u8>> {
    let account = state.store.account(account_id)?;
    let conns = state
        .pool
        .get(account_id, &account.imap, state.auth(&account)?);
    let mut conn = conns.fg.lock().await;
    imap_op!(conn, conn.fetch_full(folder, uid))
}

/// Body from cache, or fetched from the server and cached.
pub(crate) async fn load_body(
    state: &AppState,
    summary: &MessageSummary,
) -> Result<crate::db::Body> {
    if let Some(body) = state.db.body(summary.id)? {
        return Ok(body);
    }
    let raw = fetch_raw(state, &summary.account_id, &summary.folder, summary.uid).await?;
    let parsed = mailparse::parse_full(&raw)?;
    state.db.save_body(summary.id, &parsed.body)?;
    if parsed.has_attachments != summary.has_attachments {
        state
            .db
            .set_has_attachments(summary.id, parsed.has_attachments)?;
    }
    Ok(parsed.body)
}

/// `peek`: for printing, saving and properties, which leave it unread.
#[tauri::command]
pub async fn message_get(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    peek: Option<bool>,
) -> CmdResult<MessageFull> {
    let mut summary = state
        .db
        .summary(id)
        .map_err(err)?
        .ok_or("message not found")?;
    let body = load_body(&state, &summary).await.map_err(err)?;
    let (headers, _) = state
        .db
        .headers(id)
        .map_err(err)?
        .ok_or("message not found")?;
    summary.has_attachments = !body.attachments.is_empty();
    if !summary.seen && peek != Some(true) {
        summary.seen = true;
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move {
            let st = app2.state::<AppState>();
            if let Err(e) = set_flag(&app2, &st, &[id], "seen", true).await {
                log::warn!("mark seen failed: {e:#}");
            }
        });
    }
    Ok(MessageFull {
        summary,
        cc: body.cc,
        reply_to: body.reply_to,
        message_id: headers.message_id,
        html: body.html,
        text: body.text,
        attachments: body.attachments,
        has_remote_content: body.has_remote,
        invite: body.invite,
        pgp: body.pgp,
    })
}

pub(crate) async fn attachment_data(
    state: &AppState,
    message_id: i64,
    index: usize,
) -> Result<(String, String, Vec<u8>)> {
    let s = state
        .db
        .summary(message_id)?
        .ok_or_else(|| anyhow!("message not found"))?;
    let raw = fetch_raw(state, &s.account_id, &s.folder, s.uid).await?;
    // An encrypted letter's attachments are inside its encryption.
    let raw = crate::pgpmail::readable(state, &s, raw)?;
    mailparse::attachment(&raw, index)
}

pub(crate) fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        "attachment".into()
    } else {
        cleaned
    }
}

#[tauri::command]
pub async fn attachment_save(
    app: AppHandle,
    state: State<'_, AppState>,
    message_id: i64,
    index: usize,
) -> CmdResult<Option<String>> {
    let (name, _ctype, data) = attachment_data(&state, message_id, index)
        .await
        .map_err(err)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file().set_file_name(safe_file_name(&name));
    if let Ok(dir) = app.path().download_dir() {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file(move |p| {
        let _ = tx.send(p);
    });
    let Some(path) = rx.await.ok().flatten() else {
        return Ok(None);
    };
    let path: PathBuf = path.into_path().map_err(|e| e.to_string())?;
    tokio::fs::write(&path, data)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[tauri::command]
pub async fn attachment_open(
    app: AppHandle,
    state: State<'_, AppState>,
    message_id: i64,
    index: usize,
) -> CmdResult<()> {
    let (name, _ctype, data) = attachment_data(&state, message_id, index)
        .await
        .map_err(err)?;
    let dir = state
        .cache_dir
        .join("attachments")
        .join(message_id.to_string());
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let path = dir.join(safe_file_name(&name));
    tokio::fs::write(&path, data)
        .await
        .map_err(|e| e.to_string())?;
    app.opener()
        .open_path(path.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// What "View source" shows at most; the rest is in the saved .eml.
const SOURCE_LIMIT: usize = 2 * 1024 * 1024;

#[tauri::command]
pub async fn message_source(state: State<'_, AppState>, id: i64) -> CmdResult<MessageSource> {
    let s = state
        .db
        .summary(id)
        .map_err(err)?
        .ok_or("message not found")?;
    let raw = fetch_raw(&state, &s.account_id, &s.folder, s.uid)
        .await
        .map_err(err)?;
    let size = raw.len();
    let shown = &raw[..size.min(SOURCE_LIMIT)];
    Ok(MessageSource {
        text: String::from_utf8_lossy(shown).into_owned(),
        size,
        truncated: size > SOURCE_LIMIT,
    })
}

#[tauri::command]
pub async fn message_headers(state: State<'_, AppState>, id: i64) -> CmdResult<MessageHeaders> {
    let s = state
        .db
        .summary(id)
        .map_err(err)?
        .ok_or("message not found")?;
    let (folder, uid) = (s.folder.clone(), s.uid);
    let raw = with_fg(&state, &s.account_id, move |c| {
        Box::pin(async move { c.fetch_header(&folder, uid).await })
    })
    .await
    .map_err(err)?;
    let size = state.db.size(id).map_err(err)?;
    Ok(MessageHeaders {
        raw: String::from_utf8_lossy(&raw).trim_end().to_string(),
        size,
    })
}

/// Ask where to save, starting in Downloads with a name from the subject.
async fn ask_save_path(app: &AppHandle, subject: &str, filter: &str, ext: &str) -> Option<PathBuf> {
    let base: String = safe_file_name(subject).chars().take(80).collect();
    let base = if base == "attachment" {
        "message".to_string()
    } else {
        base
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .file()
        .set_file_name(format!("{}.{ext}", base.trim()))
        .add_filter(filter, &[ext]);
    if let Ok(dir) = app.path().download_dir() {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file(move |p| {
        let _ = tx.send(p);
    });
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

/// Save the message exactly as it is on the server (.eml opens in any mail app).
#[tauri::command]
pub async fn message_save_eml(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<String>> {
    let s = state
        .db
        .summary(id)
        .map_err(err)?
        .ok_or("message not found")?;
    let raw = fetch_raw(&state, &s.account_id, &s.folder, s.uid)
        .await
        .map_err(err)?;
    let Some(path) =
        ask_save_path(&app, &s.subject, i18n::t(&state.lang(), "mailFile"), "eml").await
    else {
        return Ok(None);
    };
    tokio::fs::write(&path, raw)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(path.to_string_lossy().to_string()))
}

/// Save as PDF: `html` is the page the frontend prints (headers and body).
#[tauri::command]
pub async fn message_save_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    html: String,
) -> CmdResult<Option<String>> {
    let s = state
        .db
        .summary(id)
        .map_err(err)?
        .ok_or("message not found")?;
    let Some(path) = ask_save_path(&app, &s.subject, "PDF", "pdf").await else {
        return Ok(None);
    };
    let dir = state.cache_dir.join("print");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let page = dir.join(format!("{}.html", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&page, html)
        .await
        .map_err(|e| e.to_string())?;
    let r = crate::print::to_pdf(&app, &page, &path).await;
    let _ = tokio::fs::remove_file(&page).await;
    r.map_err(err)?;
    Ok(Some(path.to_string_lossy().to_string()))
}

/// "name@example.com" or "@example.com"; None if it is neither.
fn block_entry(input: &str) -> Option<String> {
    let e = input
        .trim()
        .trim_matches(|c| c == '<' || c == '>')
        .to_lowercase();
    let (local, domain) = e.rsplit_once('@').unwrap_or(("", &e));
    let domain_ok = domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains(char::is_whitespace);
    if !domain_ok || local.contains(char::is_whitespace) {
        return None;
    }
    Some(if local.is_empty() {
        format!("@{domain}")
    } else {
        format!("{local}@{domain}")
    })
}

/// Add a sender or domain to the block list (its inbox mail moves to Spam
/// now and on arrival), or take it off (mail already in Spam stays there).
#[tauri::command]
pub async fn sender_block(
    app: AppHandle,
    state: State<'_, AppState>,
    entry: String,
    blocked: bool,
) -> CmdResult<BlockResult> {
    let entry = block_entry(&entry).ok_or("not an address or a domain")?;
    let mut settings = state.store.settings();
    settings.blocked_senders.retain(|e| *e != entry);
    if blocked {
        settings.blocked_senders.push(entry.clone());
    }
    state.store.set_settings(settings.clone()).map_err(err)?;
    let _ = app.emit("settings-changed", settings.clone());
    let mut moved = 0;
    if blocked {
        let enabled: Vec<String> = state
            .store
            .accounts()
            .into_iter()
            .filter(|a| a.enabled)
            .map(|a| a.id)
            .collect();
        let one = [entry];
        let ids: Vec<i64> = state
            .db
            .inbox_senders()
            .map_err(err)?
            .into_iter()
            .filter(|(_, acc, addr)| enabled.contains(acc) && sync::is_blocked(addr, &one))
            .map(|(id, ..)| id)
            .collect();
        moved = ids.len();
        if !ids.is_empty() {
            move_messages(&app, &state, &ids, Target::Role("junk"))
                .await
                .map_err(err)?;
        }
    }
    Ok(BlockResult { settings, moved })
}

// ---- actions ---------------------------------------------------------------

fn group(locs: Vec<Location>) -> BTreeMap<(String, String), Vec<Location>> {
    let mut map: BTreeMap<(String, String), Vec<Location>> = BTreeMap::new();
    for l in locs {
        map.entry((l.account_id.clone(), l.folder.clone()))
            .or_default()
            .push(l);
    }
    map
}

pub(crate) async fn with_fg<F, T>(state: &AppState, account_id: &str, f: F) -> Result<T>
where
    F: for<'c> FnOnce(
        &'c mut imap::Conn,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
    >,
{
    with_fg_for(state, account_id, imap::OP_TIMEOUT, f).await
}

/// `with_fg` that gives up sooner: a dropped connection is noticed in `limit`.
pub(crate) async fn with_fg_for<F, T>(
    state: &AppState,
    account_id: &str,
    limit: std::time::Duration,
    f: F,
) -> Result<T>
where
    F: for<'c> FnOnce(
        &'c mut imap::Conn,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
    >,
{
    let account = state.store.account(account_id)?;
    let conns = state
        .pool
        .get(account_id, &account.imap, state.auth(&account)?);
    let mut conn = conns.fg.lock().await;
    let r = match tokio::time::timeout(limit, f(&mut conn)).await {
        Ok(r) => r,
        Err(_) => Err(anyhow!("IMAP operation timed out")),
    };
    if r.is_err() {
        conn.reset();
    }
    r
}

/// `with_fg_for`, tried again once on a fresh connection when the kept one turned
/// out to be dead (sleep, another Wi-Fi, a restarted server): only a second failure
/// means the server cannot be reached. Only after a quick failure: one that waited
/// out a timeout already took long, and a second wait would double it.
pub(crate) async fn with_fg_retry<F, T>(
    state: &AppState,
    account_id: &str,
    limit: std::time::Duration,
    f: F,
) -> Result<T>
where
    F: for<'c> Fn(
        &'c mut imap::Conn,
    )
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>>,
{
    let started = std::time::Instant::now();
    match with_fg_for(state, account_id, limit, &f).await {
        Err(e)
            if crate::net::is_offline(&e)
                && started.elapsed() < std::time::Duration::from_secs(5) =>
        {
            log::info!("IMAP {account_id}: {e:#}; again on a new connection");
            with_fg_for(state, account_id, limit, &f).await
        }
        r => r,
    }
}

pub(crate) async fn set_flag(
    app: &AppHandle,
    state: &AppState,
    ids: &[i64],
    column: &'static str,
    value: bool,
) -> Result<()> {
    let locs = state.db.locate(ids)?;
    state.db.set_flag(ids, column, value)?;
    if column == "seen" {
        for l in locs.iter().filter(|l| l.seen != value) {
            state
                .db
                .adjust_unseen(&l.account_id, &l.folder, if value { -1 } else { 1 })?;
        }
    }
    emit_changed(app, None, column == "seen", true);
    sync::update_unread_badge(app);
    let imap_flag = match column {
        "seen" => "\\Seen",
        "flagged" => "\\Flagged",
        _ => "\\Answered",
    };
    let query = format!(
        "{}FLAGS.SILENT ({imap_flag})",
        if value { "+" } else { "-" }
    );
    for ((account_id, folder), items) in group(locs) {
        let uids = imap::uid_set(&items.iter().map(|l| l.uid).collect::<Vec<_>>());
        let q = query.clone();
        with_fg(state, &account_id, move |c| {
            Box::pin(async move { c.store(&folder, &uids, &q).await })
        })
        .await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn messages_set_seen(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
    seen: bool,
) -> CmdResult<()> {
    set_flag(&app, &state, &ids, "seen", seen)
        .await
        .map_err(err)
}

/// Mark everything in a folder as read, on the server too (the inbox's menu
/// in the sidebar). Messages not downloaded yet are included.
#[tauri::command]
pub async fn folder_mark_read(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    path: String,
) -> CmdResult<()> {
    state.db.folder_all_seen(&account_id, &path).map_err(err)?;
    emit_changed(&app, Some(&account_id), true, true);
    sync::update_unread_badge(&app);
    let p = path.clone();
    with_fg(&state, &account_id, move |c| {
        Box::pin(async move {
            if c.select(&p).await?.exists > 0 {
                c.store(&p, "1:*", r"+FLAGS.SILENT (\Seen)").await?;
            }
            Ok(())
        })
    })
    .await
    .map_err(err)
}

/// Permanently delete everything in a spam or trash folder.
#[tauri::command]
pub async fn folder_empty(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    path: String,
) -> CmdResult<()> {
    let role = state.db.folder_role(&account_id, &path).map_err(err)?;
    if !matches!(role.as_deref(), Some("junk" | "trash")) {
        return Err("only spam and trash can be emptied".into());
    }
    let p = path.clone();
    with_fg(&state, &account_id, move |c| {
        Box::pin(async move {
            if c.select(&p).await?.exists > 0 {
                c.delete_uids(&p, "1:*").await?;
            }
            Ok(())
        })
    })
    .await
    .map_err(err)?;
    state.db.folder_emptied(&account_id, &path).map_err(err)?;
    emit_changed(&app, Some(&account_id), true, true);
    sync::update_unread_badge(&app);
    Ok(())
}

#[tauri::command]
pub async fn messages_set_flagged(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
    flagged: bool,
) -> CmdResult<()> {
    set_flag(&app, &state, &ids, "flagged", flagged)
        .await
        .map_err(err)
}

pub(crate) enum Target {
    Role(&'static str),
    Path(String),
}

/// Resolve a destination folder for an account; archive falls back to
/// "All Mail" (Gmail) and then to a newly created "Archive".
async fn resolve_target(
    state: &AppState,
    account_id: &str,
    target: &Target,
) -> Result<Option<String>> {
    match target {
        Target::Path(p) => Ok(Some(p.clone())),
        Target::Role(role) => {
            if let Some(p) = state.db.folder_by_role(account_id, role)? {
                return Ok(Some(p));
            }
            if *role == "archive" {
                if let Some(p) = state.db.folder_by_role(account_id, "all")? {
                    return Ok(Some(p));
                }
                with_fg(state, account_id, |c| {
                    Box::pin(async move { c.create("Archive").await })
                })
                .await?;
                return Ok(Some("Archive".into()));
            }
            Ok(None)
        }
    }
}

pub(crate) async fn move_messages(
    app: &AppHandle,
    state: &AppState,
    ids: &[i64],
    target: Target,
) -> Result<()> {
    move_messages_where(app, state, ids, target)
        .await
        .map(|_| ())
}

/// `move_messages`, telling where each letter went: to a folder, or nowhere
/// (removed for good). Letters already there are left out.
pub(crate) async fn move_messages_where(
    app: &AppHandle,
    state: &AppState,
    ids: &[i64],
    target: Target,
) -> Result<Vec<(i64, Option<String>)>> {
    let mut went = Vec::new();
    let locs = state.db.locate(ids)?;
    for ((account_id, folder), items) in group(locs) {
        let src_role = state.db.folder_role(&account_id, &folder)?;
        let uids = imap::uid_set(&items.iter().map(|l| l.uid).collect::<Vec<_>>());
        let item_ids: Vec<i64> = items.iter().map(|l| l.id).collect();
        let unseen = items.iter().filter(|l| !l.seen).count() as i64;

        let dest = match &target {
            // Delete: from Trash (or with no Trash folder) remove permanently.
            Target::Role("trash") if src_role.as_deref() == Some("trash") => None,
            // "Spam" pressed inside Spam means "not spam".
            Target::Role("junk") if src_role.as_deref() == Some("junk") => {
                resolve_target(state, &account_id, &Target::Role("inbox")).await?
            }
            t => resolve_target(state, &account_id, t).await?,
        };
        if dest.as_deref() == Some(folder.as_str()) {
            continue;
        }
        went.extend(item_ids.iter().map(|i| (*i, dest.clone())));
        let (f, u) = (folder.clone(), uids.clone());
        match dest {
            Some(dest) => {
                with_fg(state, &account_id, move |c| {
                    Box::pin(async move { c.move_uids(&f, &u, &dest).await })
                })
                .await?
            }
            None => {
                with_fg(state, &account_id, move |c| {
                    Box::pin(async move { c.delete_uids(&f, &u).await })
                })
                .await?
            }
        }
        state.db.delete_ids(&item_ids)?;
        if unseen > 0 {
            state.db.adjust_unseen(&account_id, &folder, -unseen)?;
        }
    }
    emit_changed(app, None, true, true);
    sync::update_unread_badge(app);
    Ok(went)
}

#[tauri::command]
pub async fn messages_archive(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> CmdResult<()> {
    move_messages(&app, &state, &ids, Target::Role("archive"))
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn messages_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> CmdResult<()> {
    // A deleted letter's AI chats go with it.
    for &id in &ids {
        if let Ok(key) = state.db.chat_key(id) {
            let _ = state.db.chats_drop(&key);
        }
    }
    move_messages(&app, &state, &ids, Target::Role("trash"))
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn messages_spam(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
) -> CmdResult<()> {
    move_messages(&app, &state, &ids, Target::Role("junk"))
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn messages_move(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<i64>,
    account_id: String,
    path: String,
) -> CmdResult<()> {
    // Cross-account moves are not supported over IMAP: keep same-account ids.
    let same: Vec<i64> = state
        .db
        .locate(&ids)
        .map_err(err)?
        .into_iter()
        .filter(|l| l.account_id == account_id)
        .map(|l| l.id)
        .collect();
    move_messages(&app, &state, &same, Target::Path(path))
        .await
        .map_err(err)
}

// ---- compose ---------------------------------------------------------------

fn signature_html(account: &Account) -> String {
    if account.signature.trim().is_empty() {
        return String::new();
    }
    format!(
        "<div class=\"vistivka-signature\">{}</div>",
        escape_html(account.signature.trim()).replace('\n', "<br>")
    )
}

fn fmt_addr(a: &Addr) -> String {
    if a.name.is_empty() {
        a.address.clone()
    } else {
        format!("\"{}\" <{}>", a.name.replace('"', ""), a.address)
    }
}

fn fmt_addr_html(a: &Addr) -> String {
    if a.name.is_empty() {
        escape_html(&a.address)
    } else {
        format!(
            "{} &lt;{}&gt;",
            escape_html(&a.name),
            escape_html(&a.address)
        )
    }
}

fn prefixed(subject: &str, prefix: &str) -> String {
    let lower = subject.trim().to_lowercase();
    let p = prefix.to_lowercase();
    if lower.starts_with(&p) {
        subject.trim().to_string()
    } else {
        format!("{prefix} {}", subject.trim())
    }
}

fn local_date(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_default()
}

/// `decrypt`: quote an encrypted letter decrypted (the compose window; an AI
/// program over MCP gets no decrypted text).
pub(crate) async fn build_compose_init(
    state: &AppState,
    req: &ComposeRequest,
    decrypt: bool,
) -> Result<ComposeInit> {
    if req.mode == ComposeMode::Draft {
        return Err(anyhow!("a draft is opened with drafts::open"));
    }
    let lang = state.lang();
    let default = state
        .store
        .default_account()
        .ok_or_else(|| anyhow!("no accounts"))?;
    let Some(source_id) = req.message_id.filter(|_| req.mode != ComposeMode::New) else {
        let from = req
            .account_id
            .as_deref()
            .and_then(|id| state.store.account(id).ok())
            .unwrap_or(default);
        let sig = signature_html(&from);
        return Ok(ComposeInit {
            mode: ComposeMode::New,
            account_id: from.id.clone(),
            to: req.to.clone().unwrap_or_default(),
            cc: String::new(),
            bcc: String::new(),
            subject: String::new(),
            html: if sig.is_empty() {
                String::new()
            } else {
                format!("<p><br></p><p><br></p>{sig}")
            },
            in_reply_to: None,
            references: None,
            source_message_id: None,
            forward_attachments: vec![],
            forward_selected: vec![],
            attachments: vec![],
            replied: false,
            draft_id: smtp::new_message_id(&from.email),
            on_server: false,
            sign: crate::pgpmail::sign_default(state, &from),
            encrypt: false,
        });
    };

    let s = state
        .db
        .summary(source_id)?
        .ok_or_else(|| anyhow!("message not found"))?;
    let account = state.store.account(&s.account_id).unwrap_or(default);
    let mut body = load_body(state, &s).await?;
    // An encrypted letter's answer is encrypted too, and quotes it decrypted.
    let encrypted = body.pgp == "encrypted";
    if encrypted && decrypt {
        if let Some(inner) = crate::pgpmail::decrypted_body(state, &s).await {
            body.html = inner.html;
            body.text = inner.text;
            body.attachments = inner.attachments;
        }
    }
    let (headers, _) = state
        .db
        .headers(source_id)?
        .ok_or_else(|| anyhow!("message not found"))?;
    let me = account.email.to_lowercase();
    let original = match (&body.html, &body.text) {
        (Some(h), _) => h.clone(),
        (None, Some(t)) => format!(
            "<div style=\"white-space:pre-wrap\">{}</div>",
            escape_html(t)
        ),
        _ => String::new(),
    };
    let sig = signature_html(&account);
    let date = local_date(s.date);
    let from_name = if s.from.name.is_empty() {
        s.from.address.clone()
    } else {
        s.from.name.clone()
    };

    let (to, cc, subject, intro, attachments) = match req.mode {
        ComposeMode::Forward => {
            let mut intro = format!("{}<br>", i18n::t(&lang, "forwarded"));
            intro += &format!(
                "<b>{}:</b> {}<br>",
                i18n::t(&lang, "from"),
                fmt_addr_html(&s.from)
            );
            intro += &format!(
                "<b>{}:</b> {}<br>",
                i18n::t(&lang, "date"),
                escape_html(&date)
            );
            intro += &format!(
                "<b>{}:</b> {}<br>",
                i18n::t(&lang, "subject"),
                escape_html(&s.subject)
            );
            let to_list: Vec<String> = s.to.iter().map(fmt_addr_html).collect();
            intro += &format!(
                "<b>{}:</b> {}<br><br>",
                i18n::t(&lang, "to"),
                to_list.join(", ")
            );
            (
                String::new(),
                String::new(),
                prefixed(&s.subject, "Fwd:"),
                intro,
                body.attachments.clone(),
            )
        }
        _ => {
            let reply_to = body
                .reply_to
                .first()
                .cloned()
                .unwrap_or_else(|| s.from.clone());
            let mut to = vec![reply_to.clone()];
            let mut cc = Vec::new();
            if req.mode == ComposeMode::ReplyAll {
                for a in &s.to {
                    if a.address.to_lowercase() != me
                        && !to
                            .iter()
                            .any(|x| x.address.eq_ignore_ascii_case(&a.address))
                    {
                        to.push(a.clone());
                    }
                }
                for a in &body.cc {
                    if a.address.to_lowercase() != me
                        && !to
                            .iter()
                            .any(|x| x.address.eq_ignore_ascii_case(&a.address))
                    {
                        cc.push(a.clone());
                    }
                }
            }
            let intro = i18n::t(&lang, "wrote")
                .replace("{date}", &date)
                .replace("{name}", &escape_html(&from_name));
            (
                to.iter().map(fmt_addr).collect::<Vec<_>>().join(", "),
                cc.iter().map(fmt_addr).collect::<Vec<_>>().join(", "),
                prefixed(&s.subject, "Re:"),
                format!("{intro}<br>"),
                vec![],
            )
        }
    };

    let html = format!(
        "<p><br></p>{sig}<div class=\"vistivka-quote\"><p>{intro}</p><blockquote style=\"margin:0 0 0 .8ex;border-left:2px solid #9ca3af;padding-left:1ex\">{original}</blockquote></div>"
    );
    let is_reply = req.mode != ComposeMode::Forward;
    let references = if is_reply && !headers.message_id.is_empty() {
        Some(
            format!("{} {}", headers.references, headers.message_id)
                .trim()
                .to_string(),
        )
    } else {
        None
    };
    Ok(ComposeInit {
        mode: req.mode,
        account_id: account.id.clone(),
        to,
        cc,
        bcc: String::new(),
        subject,
        html,
        in_reply_to: if is_reply && !headers.message_id.is_empty() {
            Some(headers.message_id.clone())
        } else {
            None
        },
        references,
        source_message_id: Some(source_id),
        forward_selected: attachments.iter().map(|a| a.index).collect(),
        forward_attachments: attachments,
        attachments: vec![],
        replied: is_reply,
        draft_id: smtp::new_message_id(&account.email),
        on_server: false,
        sign: crate::pgpmail::sign_default(state, &account),
        encrypt: encrypted,
    })
}

#[tauri::command]
pub async fn compose_open(
    app: AppHandle,
    state: State<'_, AppState>,
    req: ComposeRequest,
) -> CmdResult<()> {
    let mut init = match (req.mode, req.message_id) {
        (ComposeMode::Draft, Some(id)) => crate::drafts::open(&app, &state, id).await,
        _ => build_compose_init(&state, &req, true).await,
    }
    .map_err(err)?;
    if let Some(text) = req.prefill.as_deref().filter(|t| !t.trim().is_empty()) {
        // In place of the empty line left for typing, above the signature and quote.
        init.html = match init.html.strip_prefix("<p><br></p>") {
            Some(rest) => format!("{text}<p><br></p>{rest}"),
            None => format!("{text}{}", init.html),
        };
    }
    open_compose(&app, &state, init)
}

/// A compose window with this content (also for a draft an AI program wrote).
pub(crate) fn open_compose(app: &AppHandle, state: &AppState, init: ComposeInit) -> CmdResult<()> {
    let app = app.clone();
    let label = format!(
        "compose-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let title = if init.subject.is_empty() {
        "Vistivka".to_string()
    } else {
        init.subject.clone()
    };
    state.compose.lock().unwrap().insert(label.clone(), init);
    // In the theme's colours from the first frame, and hidden until the page
    // is drawn: no white flash in a dark theme. The main window follows the
    // chosen theme (or the system's), so it says which one.
    let dark =
        app.get_webview_window("main").and_then(|w| w.theme().ok()) == Some(tauri::Theme::Dark);
    let (bg, theme) = if dark {
        (
            tauri::window::Color(0x19, 0x19, 0x1c, 0xff),
            tauri::Theme::Dark,
        )
    } else {
        (
            tauri::window::Color(0xf3, 0xf4, 0xf7, 0xff),
            tauri::Theme::Light,
        )
    };
    let builder = tauri::WebviewWindowBuilder::new(
        &app,
        &label,
        tauri::WebviewUrl::App("index.html#compose".into()),
    )
    .title(title);
    let (w, h) = crate::fit_screen(&app, 920.0, 720.0);
    let builder = builder
        .inner_size(w, h)
        .min_inner_size(640.0, 420.0)
        .center()
        .visible(false)
        .background_color(bg)
        .theme(Some(theme));
    crate::with_browser_args(builder, &state.browser_args)
        .build()
        .map_err(|e| e.to_string())?;
    // The page shows itself once drawn; this is a safety net.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        if let Some(w) = app.get_webview_window(&label) {
            if !w.is_visible().unwrap_or(true) {
                let _ = w.show();
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub fn compose_init(window: WebviewWindow, state: State<'_, AppState>) -> CmdResult<ComposeInit> {
    if let Some(init) = state.compose.lock().unwrap().get(window.label()).cloned() {
        return Ok(init);
    }
    let default = state.store.default_account().ok_or("no accounts")?;
    Ok(ComposeInit {
        mode: ComposeMode::New,
        account_id: default.id.clone(),
        to: String::new(),
        cc: String::new(),
        bcc: String::new(),
        subject: String::new(),
        html: String::new(),
        in_reply_to: None,
        references: None,
        source_message_id: None,
        forward_attachments: vec![],
        forward_selected: vec![],
        attachments: vec![],
        replied: false,
        draft_id: smtp::new_message_id(&default.email),
        on_server: false,
        sign: crate::pgpmail::sign_default(&state, &default),
        encrypt: false,
    })
}

#[tauri::command]
pub async fn compose_pick_files(app: AppHandle) -> CmdResult<Vec<LocalAttachment>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_files(move |files| {
        let _ = tx.send(files);
    });
    let files = rx.await.ok().flatten().unwrap_or_default();
    let mut out = Vec::new();
    for f in files {
        let Ok(path) = f.into_path() else { continue };
        let size = tokio::fs::metadata(&path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".into());
        out.push(LocalAttachment {
            path: path.to_string_lossy().to_string(),
            name,
            size,
        });
    }
    Ok(out)
}

fn provider_saves_sent(account: &Account) -> bool {
    let h = account.smtp.host.to_ascii_lowercase();
    h.ends_with("gmail.com")
        || h.ends_with("googlemail.com")
        || h.contains("office365.com")
        || h.contains("outlook.com")
}

#[tauri::command]
pub async fn compose_send(
    app: AppHandle,
    state: State<'_, AppState>,
    msg: OutgoingMessage,
) -> CmdResult<SendResult> {
    let r: Result<SendResult> = async {
        let account = state.store.account(&msg.account_id)?;
        let auth = state.auth(&account)?;
        let attachments = load_attachments(&state, &msg, false).await?;
        let seal = crate::pgpmail::seal(&state, &account, &msg)?;

        let built = smtp::build_sealed(
            &account,
            smtp::Outgoing {
                to: &msg.to,
                cc: &msg.cc,
                bcc: &msg.bcc,
                subject: &msg.subject,
                html: &msg.html,
                in_reply_to: msg.in_reply_to.as_deref(),
                references: msg.references.as_deref(),
                attachments,
            },
            seal,
        )?;
        let replied_src = msg.source_message_id.filter(|_| msg.replied);

        match smtp::send(&account.smtp, &auth, &built).await {
            Ok(()) => {
                after_sent(&app, &state, &account, built.raw, replied_src).await;
                Ok(SendResult { queued: false })
            }
            Err(f) if f.retry => {
                // No connection: keep it in the outbox; the retry loop sends it.
                let to_text = [msg.to.as_str(), msg.cc.as_str(), msg.bcc.as_str()]
                    .iter()
                    .map(|s| s.trim().trim_matches(|c| c == ',' || c == ';').trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                let q = crate::db::Queued {
                    account_id: account.id.clone(),
                    subject: msg.subject.clone(),
                    to_text,
                    env_from: built.from,
                    env_to: built.rcpts,
                    raw: built.raw,
                    replied_src,
                };
                state.db.outbox_add(&q, &format!("{:#}", f.error))?;
                log::info!("queued in outbox: {:#}", f.error);
                outbox::changed(&app, Some(&msg.subject), None);
                Ok(SendResult { queued: true })
            }
            Err(f) => Err(f.error),
        }
    }
    .await;
    r.map_err(err)
}

/// The files of a message and the attachments of its original it forwards.
/// `lenient` (a draft): a file that is gone is left out instead of failing.
pub(crate) async fn load_attachments(
    state: &AppState,
    msg: &OutgoingMessage,
    lenient: bool,
) -> Result<Vec<smtp::OutAttachment>> {
    let mut out = Vec::new();
    for a in &msg.attachments {
        match tokio::fs::read(&a.path).await {
            Ok(data) => out.push(smtp::OutAttachment {
                name: a.name.clone(),
                content_type: smtp::guess_mime(&a.name).to_string(),
                data,
            }),
            Err(_) if lenient => log::warn!("draft: {} is gone", a.path),
            Err(e) => return Err(anyhow::Error::from(e).context(a.path.clone())),
        }
    }
    if let (Some(src), false) = (msg.source_message_id, msg.forward_attachments.is_empty()) {
        let s = state
            .db
            .summary(src)?
            .ok_or_else(|| anyhow!("original message not found"))?;
        let raw = fetch_raw(state, &s.account_id, &s.folder, s.uid).await?;
        for idx in &msg.forward_attachments {
            let (name, content_type, data) = mailparse::attachment(&raw, *idx)?;
            out.push(smtp::OutAttachment {
                name,
                content_type,
                data,
            });
        }
    }
    Ok(out)
}

/// After a message went out: the "Sent" copy and the "answered" mark.
pub(crate) async fn after_sent(
    app: &AppHandle,
    state: &AppState,
    account: &Account,
    raw: Vec<u8>,
    replied_src: Option<i64>,
) {
    if account.save_sent && !provider_saves_sent(account) {
        match state.db.folder_by_role(&account.id, "sent") {
            Ok(Some(sent)) => {
                let res = with_fg(state, &account.id, move |c| {
                    Box::pin(async move { c.append(&sent, "(\\Seen)", &raw).await })
                })
                .await;
                if let Err(e) = res {
                    log::warn!("could not save to Sent: {e:#}");
                }
            }
            Ok(None) => {}
            Err(e) => log::warn!("could not save to Sent: {e:#}"),
        }
    }
    if let Some(src) = replied_src {
        let _ = set_flag(app, state, &[src], "answered", true).await;
    }
}

// ---- outbox ----------------------------------------------------------------

#[tauri::command]
pub fn outbox_list(state: State<'_, AppState>) -> CmdResult<Vec<OutboxItem>> {
    state.db.outbox_list().map_err(err)
}

#[tauri::command]
pub fn outbox_delete(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.db.outbox_delete(id).map_err(err)?;
    outbox::changed(&app, None, None);
    Ok(())
}

/// "Send now": try this one message at once; the error goes back to the user.
#[tauri::command]
pub async fn outbox_send(app: AppHandle, id: i64) -> CmdResult<()> {
    outbox::send_now(&app, id).await.map_err(err)
}
