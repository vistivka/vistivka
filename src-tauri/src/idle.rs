//! Push mail: one IMAP IDLE connection per enabled account watches the inbox
//! (RFC 2177). When the server announces a change, the inbox is synced at
//! once; the periodic check stays as a fallback and for other folders.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use async_imap::extensions::idle::IdleResponse;
use tauri::{AppHandle, Manager};

use crate::{imap, sync, AppState};

/// Re-issue IDLE this often: servers drop idle clients after 30 min (RFC 2177),
/// and a connection that died during sleep is noticed within this time.
const REIDLE: Duration = Duration::from_secs(9 * 60);
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
const RETRY_MIN: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(10 * 60);

/// Running watchers by account id.
#[derive(Default)]
pub struct Watchers(Mutex<HashMap<String, tauri::async_runtime::JoinHandle<()>>>);

impl Watchers {
    /// Stop an account's watcher (its settings or credentials changed, or it was removed).
    pub fn stop(&self, account_id: &str) {
        if let Some(h) = self.0.lock().unwrap().remove(account_id) {
            h.abort();
        }
    }
}

/// Start watchers for enabled accounts that have none; stop the rest.
pub fn reconcile(app: &AppHandle) {
    let st = app.state::<AppState>();
    let push = st.store.settings().push_mail;
    let wanted: Vec<String> = st
        .store
        .accounts()
        .into_iter()
        .filter(|a| push && a.enabled)
        .map(|a| a.id)
        .collect();
    let mut map = st.idle.0.lock().unwrap();
    map.retain(|id, h| {
        let keep = wanted.contains(id) && !h.inner().is_finished();
        if !keep {
            h.abort();
        }
        keep
    });
    for id in wanted {
        map.entry(id.clone())
            .or_insert_with(|| tauri::async_runtime::spawn(watch(app.clone(), id)));
    }
}

/// Restart one account's watcher, e.g. after its settings were saved.
pub fn restart(app: &AppHandle, account_id: &str) {
    app.state::<AppState>().idle.stop(account_id);
    reconcile(app);
}

enum End {
    /// The server can't push: the periodic check is all there is.
    Unsupported,
    /// The connection broke after working for a while.
    Lost(anyhow::Error),
}

async fn watch(app: AppHandle, account_id: String) {
    // Let the startup sync go first.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut retry = RETRY_MIN;
    let mut first = true;
    loop {
        let started = Instant::now();
        match watch_once(&app, &account_id, !first).await {
            Ok(End::Unsupported) => {
                log::info!("{account_id}: server has no IDLE, using periodic checks");
                return;
            }
            Ok(End::Lost(e)) | Err(e) => {
                log::warn!("{account_id}: push connection: {e:#}");
                if started.elapsed() > Duration::from_secs(120) {
                    retry = RETRY_MIN;
                }
            }
        }
        first = false;
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(RETRY_MAX);
    }
}

/// Connect, select the inbox and idle until the connection fails. `catch_up`:
/// sync once after connecting, for mail that came while we were disconnected.
async fn watch_once(app: &AppHandle, account_id: &str, catch_up: bool) -> Result<End> {
    let (acc, auth, inbox) = {
        let st = app.state::<AppState>();
        let acc = st.store.account(account_id)?;
        let auth = st.auth(&acc)?;
        let inbox = st
            .db
            .folder_by_role(&acc.id, "inbox")?
            .unwrap_or_else(|| "INBOX".into());
        (acc, auth, inbox)
    };
    let mut session = imap::connect(&acc.imap, &auth).await?;
    let caps = step(session.capabilities()).await.context("CAPABILITY")?;
    if !caps.has_str("IDLE") {
        let _ = session.logout().await;
        return Ok(End::Unsupported);
    }
    step(session.examine(&inbox))
        .await
        .with_context(|| format!("EXAMINE {inbox}"))?;
    if catch_up {
        spawn_sync(app, account_id);
    }

    loop {
        let mut handle = session.idle();
        step(handle.init()).await.context("IDLE")?;
        let begun = Instant::now();
        let (wait, stop) = handle.wait_with_timeout(REIDLE);
        // Dropping the stop source ends the wait: re-IDLE even if the server
        // keeps the line busy with "still here" messages.
        let timer = tokio::spawn(async move {
            tokio::time::sleep(REIDLE).await;
            drop(stop);
        });
        let res = wait.await;
        timer.abort();
        let changed = match res {
            Ok(IdleResponse::NewData(_)) => true,
            Ok(IdleResponse::Timeout) => false,
            // Also what a closed connection looks like: tell them apart by time.
            Ok(IdleResponse::ManualInterrupt)
                if begun.elapsed() + Duration::from_secs(5) >= REIDLE =>
            {
                false
            }
            Ok(IdleResponse::ManualInterrupt) => {
                return Ok(End::Lost(anyhow!("connection closed")))
            }
            Err(e) => return Ok(End::Lost(anyhow!(e).context("IDLE"))),
        };
        session = match step(handle.done()).await {
            Ok(s) => s,
            Err(e) => return Ok(End::Lost(e.context("DONE"))),
        };
        if changed {
            spawn_sync(app, account_id);
        }
    }
}

fn spawn_sync(app: &AppHandle, account_id: &str) {
    let (app, id) = (app.clone(), account_id.to_string());
    tauri::async_runtime::spawn(async move { sync::sync_inbox(&app, &id).await });
}

async fn step<T, E>(fut: impl std::future::Future<Output = std::result::Result<T, E>>) -> Result<T>
where
    E: std::error::Error + Send + Sync + 'static,
{
    tokio::time::timeout(STEP_TIMEOUT, fut)
        .await
        .map_err(|_| anyhow!("timed out"))?
        .map_err(Into::into)
}
