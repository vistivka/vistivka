//! The data folder (accounts, settings, sealed passwords, mail): where it is,
//! moving it, the master password, and picking up what another computer
//! changed in it through a synced folder.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::store::{self, Changes};
use crate::{idle, sync, AppState};

/// How often to look at the data folder for changes from elsewhere.
const WATCH: Duration = Duration::from_secs(4);
/// Every this many looks, renew the note that this computer uses the folder's mail (a minute).
const BEAT_EVERY: u32 = 15;
/// A master password shorter than this is refused.
const MASTER_MIN: usize = 8;

type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataInfo {
    dir: String,
    is_default: bool,
    /// "none", "locked" or "set".
    master: &'static str,
    /// The folder of the mail cache in use.
    mail_dir: String,
    /// Bytes it takes on disk.
    mail_size: u64,
    /// The cache is this computer's own, not the data folder's.
    mail_local: bool,
    /// The computer using the data folder's mail meanwhile (none: the folder
    /// could not be written).
    mail_busy_by: Option<String>,
}

fn info(state: &AppState) -> DataInfo {
    let (in_folder, busy_by) = state.mail.state();
    DataInfo {
        dir: state.store.dir().to_string_lossy().into_owned(),
        is_default: state.store.is_default_dir(),
        master: state.store.master_state(),
        mail_dir: state
            .db
            .file()
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        mail_size: state.db.disk_size(),
        mail_local: !in_folder,
        mail_busy_by: busy_by,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataChoice {
    dir: String,
    /// Accounts already there, if the folder holds Vistivka data.
    accounts: Option<usize>,
    same: bool,
}

/// Drop this computer's cached mail of accounts that are gone, and restart
/// push for accounts that changed.
pub fn tidy(app: &AppHandle, changed: &[String]) {
    let st = app.state::<AppState>();
    for id in changed {
        st.idle.stop(id);
    }
    if !st.store.accounts_known() {
        return;
    }
    let ids: HashSet<String> = st.store.accounts().into_iter().map(|a| a.id).collect();
    for id in st.db.account_ids().unwrap_or_default() {
        if !ids.contains(&id) {
            let _ = st.db.delete_account(&id);
            st.pool.remove(&id);
            st.idle.stop(&id);
            st.status.lock().unwrap().remove(&id);
        }
    }
}

/// The data changed under the app: another computer, another folder, unlock.
fn apply(app: &AppHandle, ch: &Changes) {
    let st = app.state::<AppState>();
    tidy(app, &ch.account_ids);
    if ch.secrets {
        // Push connections signed in with the old secrets.
        for a in st.store.accounts() {
            st.idle.stop(&a.id);
        }
    }
    idle::reconcile(app);
    if ch.settings {
        let _ = app.emit("settings-changed", st.store.settings());
    }
    if ch.secrets {
        crate::mcp::reload(app);
    } else if ch.settings {
        crate::mcp::apply(app);
    }
    let _ = app.emit("store-changed", info(&st));
    sync::update_unread_badge(app);
    if ch.accounts || ch.secrets || ch.settings {
        st.sync_wake.notify_one();
    }
}

/// The mail cache was swapped for another file: everything shown is reloaded.
fn mail_moved(app: &AppHandle) {
    let st = app.state::<AppState>();
    tidy(app, &[]);
    crate::sync::emit_changed(app, None, true, true);
    let _ = app.emit("store-changed", info(&st));
    sync::update_unread_badge(app);
    st.sync_wake.notify_one();
}

pub fn spawn_watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut looks = 0u32;
        loop {
            tokio::time::sleep(WATCH).await;
            let st = app.state::<AppState>();
            let ch = st.store.refresh();
            if ch.any() {
                apply(&app, &ch);
            }
            looks += 1;
            if looks.is_multiple_of(BEAT_EVERY) {
                if let Some(by) = st.mail.beat() {
                    if st.mail.lost(&st.db, by).is_ok() {
                        mail_moved(&app);
                    }
                }
            }
        }
    });
}

#[tauri::command]
pub fn data_info(state: State<'_, AppState>) -> DataInfo {
    info(&state)
}

#[tauri::command]
pub fn data_open(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    app.opener()
        .open_path(state.store.dir().to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Let the user pick a folder: one with Vistivka data (itself or its
/// "Vistivka" subfolder), or a place for it (a "Vistivka" subfolder unless
/// the folder is empty).
#[tauri::command]
pub async fn data_choose(app: AppHandle) -> CmdResult<Option<DataChoice>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |p| {
        let _ = tx.send(p);
    });
    let Some(p) = rx.await.ok().flatten() else {
        return Ok(None);
    };
    let picked = p.into_path().map_err(|e| e.to_string())?;
    let current = app.state::<AppState>().store.dir();
    let sub = picked.join("Vistivka");
    let (dir, accounts) = if store::same_dir(&picked, &current) {
        (picked, None)
    } else {
        match (store::accounts_in(&picked), store::accounts_in(&sub)) {
            (Some(n), _) => (picked, Some(n)),
            (None, Some(n)) => (sub, Some(n)),
            (None, None) => {
                let empty = std::fs::read_dir(&picked)
                    .map(|mut d| d.next().is_none())
                    .unwrap_or(true);
                (if empty { picked } else { sub }, None)
            }
        }
    };
    let same = store::same_dir(&dir, &current);
    Ok(Some(DataChoice {
        dir: dir.to_string_lossy().into_owned(),
        accounts,
        same,
    }))
}

/// Use `dir` from now on: with `carry` this folder's data moves there,
/// otherwise the data already in it is used.
#[tauri::command]
pub fn data_use(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
    carry: bool,
) -> CmdResult<DataInfo> {
    let before: Vec<String> = state.store.accounts().into_iter().map(|a| a.id).collect();
    let dir = PathBuf::from(dir);
    state.store.use_dir(&dir, carry).map_err(err)?;
    // The settings are switched; the mail follows. If it cannot, the cache in
    // use stays where it is and the folder still works.
    let mail = state.mail.switch(&state.db, &dir, carry);
    let mut ids = before;
    ids.extend(state.store.accounts().into_iter().map(|a| a.id));
    apply(
        &app,
        &Changes {
            accounts: true,
            account_ids: ids,
            settings: true,
            secrets: true,
        },
    );
    mail_moved(&app);
    mail.map_err(|e| format!("mail: {e:#}"))?;
    Ok(info(&state))
}

/// Set or change the master password: all account secrets get sealed in the
/// data folder with it.
#[tauri::command]
pub async fn master_set(app: AppHandle, password: String) -> CmdResult<DataInfo> {
    if password.chars().count() < MASTER_MIN {
        return Err("master password too short".into());
    }
    let h = app.clone();
    tauri::async_runtime::spawn_blocking(move || h.state::<AppState>().store.set_master(&password))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)?;
    let st = app.state::<AppState>();
    let _ = app.emit("store-changed", info(&st));
    Ok(info(&st))
}

/// Enter the master password on this computer. False: it is wrong.
#[tauri::command]
pub async fn master_unlock(app: AppHandle, password: String) -> CmdResult<bool> {
    let h = app.clone();
    let ok =
        tauri::async_runtime::spawn_blocking(move || h.state::<AppState>().store.unlock(&password))
            .await
            .map_err(|e| e.to_string())?
            .map_err(err)?;
    if ok {
        apply(
            &app,
            &Changes {
                secrets: true,
                ..Default::default()
            },
        );
    }
    Ok(ok)
}

/// The master password is forgotten: drop the sealed passwords.
#[tauri::command]
pub fn master_reset(app: AppHandle, state: State<'_, AppState>) -> CmdResult<DataInfo> {
    state.store.reset_master().map_err(err)?;
    apply(
        &app,
        &Changes {
            secrets: true,
            ..Default::default()
        },
    );
    Ok(info(&state))
}
