//! Outbox: messages that could not be sent because the server was out of
//! reach. They wait in the local database and go out on the next retry.

use std::time::Duration;

use anyhow::{anyhow, Result};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use crate::{smtp, AppState};

/// One sender at a time, so a message never goes out twice.
static SENDING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const RETRY: Duration = Duration::from_secs(60);

/// Tell every window the outbox changed; `queued` / `sent` name a message
/// for a notice in the main window.
pub fn changed(app: &AppHandle, queued: Option<&str>, sent: Option<&str>) {
    let _ = app.emit("outbox-changed", json!({ "queued": queued, "sent": sent }));
}

/// Try queued messages every minute, independent of the mail check interval.
pub fn spawn_retry(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(RETRY).await;
            flush(&app).await;
            crate::drafts::flush(&app).await;
        }
    });
}

/// Send whatever waits for a retry.
pub async fn flush(app: &AppHandle) {
    let ids = match app.state::<AppState>().db.outbox_due() {
        Ok(ids) => ids,
        Err(e) => {
            log::warn!("outbox: {e:#}");
            return;
        }
    };
    if ids.is_empty() {
        return;
    }
    let _guard = SENDING.lock().await;
    for id in ids {
        if let Err(e) = send(app, id, false).await {
            log::info!("outbox {id}: {e:#}");
        }
    }
}

/// "Send now" from the outbox list; also retries messages the server refused.
pub async fn send_now(app: &AppHandle, id: i64) -> Result<()> {
    let _guard = SENDING.lock().await;
    send(app, id, true).await
}

async fn send(app: &AppHandle, id: i64, manual: bool) -> Result<()> {
    let st = app.state::<AppState>();
    // Gone meanwhile (sent by an earlier run or deleted by the user).
    let Some(q) = st.db.outbox_get(id)? else {
        return Ok(());
    };
    let Ok(account) = st.store.account(&q.account_id) else {
        st.db.outbox_delete(id)?;
        changed(app, None, None);
        return Ok(());
    };
    if !account.enabled && !manual {
        return Ok(());
    }
    let auth = st.auth(&account)?;
    let built = smtp::Built {
        raw: q.raw,
        from: q.env_from,
        rcpts: q.env_to,
    };
    match smtp::send(&account.smtp, &auth, &built).await {
        Ok(()) => {
            st.db.outbox_delete(id)?;
            changed(app, None, Some(&q.subject));
            crate::commands::after_sent(app, &st, &account, built.raw, q.replied_src).await;
            Ok(())
        }
        Err(f) => {
            let text = format!("{:#}", f.error);
            st.db.outbox_failed(id, &text, !f.retry)?;
            changed(app, None, None);
            Err(anyhow!(text))
        }
    }
}
