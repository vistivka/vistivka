//! Mail at hand without the network. The full-text index catches up with mail
//! cached before it existed; and, if the user chose so, recent messages are
//! downloaded whole after each check: they open offline and their text is
//! searchable.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::imap::Conn;
use crate::models::Account;
use crate::{mailparse, AppState};

/// Larger messages are left for when they are opened.
const MAX_SIZE: i64 = 3 * 1024 * 1024;
/// Messages looked at per check of a mailbox…
const BATCH: u32 = 60;
/// …and time spent on them at most, so new mail is not held up.
const BUDGET: Duration = Duration::from_secs(30);

/// Index the mail cached before the full-text index existed, a little at a
/// time so the cache stays responsive.
pub fn spawn_index(app: AppHandle) {
    std::thread::spawn(move || loop {
        let more = app.state::<AppState>().db.fts_catch_up(400);
        match more {
            Ok(true) => std::thread::sleep(Duration::from_millis(40)),
            Ok(false) => break,
            Err(e) => {
                log::warn!("full-text index: {e:#}");
                break;
            }
        }
    });
}

/// Download the text of recent messages that have none yet (after a check, on
/// the background connection).
pub async fn prefetch(app: &AppHandle, acc: &Account, conn: &mut Conn) {
    let st = app.state::<AppState>();
    let days = st.store.settings().offline_days;
    if days == 0 {
        return;
    }
    let since = chrono::Utc::now().timestamp_millis() - i64::from(days) * 86_400_000;
    let Ok(todo) = st.db.bodiless(&acc.id, since, MAX_SIZE, BATCH) else {
        return;
    };
    let start = Instant::now();
    for (id, folder, uid) in todo {
        if start.elapsed() > BUDGET {
            break;
        }
        let raw = match tokio::time::timeout(crate::imap::OP_TIMEOUT, conn.fetch_full(&folder, uid))
            .await
        {
            Ok(Ok(raw)) => raw,
            // Deleted meanwhile: the next check drops it from the cache.
            Ok(Err(e)) if format!("{e}").contains("no longer exists") => continue,
            // Offline or the server is unhappy: next time, on a fresh connection.
            _ => {
                conn.reset();
                break;
            }
        };
        if let Ok(parsed) = mailparse::parse_full(&raw) {
            let _ = st.db.save_body(id, &parsed.body);
            let _ = st.db.set_has_attachments(id, parsed.has_attachments);
        }
    }
}
