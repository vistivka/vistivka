//! Updates. Vistivka asks the project's GitHub releases for `latest.json` (as
//! Tauri's build writes it, signed with the project's key) and offers a newer
//! version.
//!
//! How often to look is a setting (daily, weekly, never), and so is what to do
//! with a newer version: "ask" installs it only on the user's click; "auto"
//! downloads it in the background and installs it when nobody is looking:
//! every window closed to the tray (the app comes back in the tray), or when
//! the user quits.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::AppState;

type CmdResult<T> = Result<T, String>;

/// The project's releases: CI attaches `latest.json` to each.
const RELEASES: &str = "https://github.com/vistivka/vistivka/releases/latest/download/latest.json";
/// After the start, before the first look.
const FIRST_CHECK: Duration = Duration::from_secs(90);
/// How often to see whether a check is due or a quiet moment has come.
const TICK: Duration = Duration::from_secs(10 * 60);
/// A check that failed (no connection) is tried again after this long.
const RETRY_MS: i64 = 3600 * 1000;
const DAY_MS: i64 = 24 * 3600 * 1000;
/// Remembers when the last check was, so "weekly" survives restarts.
const CHECKED_FILE: &str = "update-checked";
/// Written before an update installed in the tray restarts the app: the new
/// version starts in the tray too.
const HIDDEN_FILE: &str = "update-restart-hidden";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current: String,
    pub version: String,
    /// Unix ms, if the release says.
    pub date: Option<i64>,
    pub notes: String,
}

#[derive(Default)]
pub struct Updates {
    /// The update found by the last check, ready to install.
    found: Mutex<Option<Update>>,
    /// Downloaded and signature-checked, waiting for a quiet moment: the file
    /// rather than the bytes, so the waiting costs no memory.
    ready: Mutex<Option<(Update, PathBuf)>>,
    /// A download or an install is under way.
    busy: AtomicBool,
    /// When the last check succeeded, unix ms.
    checked: AtomicI64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Where to look: the project's releases, unless the build was made for
/// another place (VISTIVKA_UPDATE_URL at build time, e.g. a fork's releases).
/// A test build also takes it from the environment.
fn address() -> String {
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("VISTIVKA_UPDATE_URL") {
        if !u.trim().is_empty() {
            return u;
        }
    }
    option_env!("VISTIVKA_UPDATE_URL")
        .filter(|u| !u.trim().is_empty())
        .unwrap_or(RELEASES)
        .to_string()
}

/// How long between checks; None: never.
fn period(setting: &str) -> Option<i64> {
    match setting {
        "never" => None,
        "weekly" => Some(7 * DAY_MS),
        _ => Some(DAY_MS),
    }
}

fn local_file(app: &AppHandle, name: &str) -> Option<PathBuf> {
    app.path().app_local_data_dir().ok().map(|d| d.join(name))
}

async fn check(app: &AppHandle) -> anyhow::Result<Option<UpdateInfo>> {
    let endpoint: tauri::Url = address().parse().map_err(|_| anyhow::anyhow!("bad-url"))?;
    // Updates come only over https (a test build also takes http).
    if endpoint.scheme() != "https" && !cfg!(debug_assertions) {
        anyhow::bail!("https-only");
    }
    let updater = app
        .updater_builder()
        .endpoints(vec![endpoint])?
        .timeout(Duration::from_secs(30))
        .build()?;
    let update = updater.check().await?;
    let info = update.as_ref().map(|u| UpdateInfo {
        current: u.current_version.clone(),
        version: u.version.clone(),
        date: u.date.map(|d| d.unix_timestamp() * 1000),
        notes: u.body.clone().unwrap_or_default(),
    });
    let st = app.state::<Updates>();
    *st.found.lock().unwrap() = update;
    let now = now_ms();
    st.checked.store(now, Ordering::SeqCst);
    if let Some(f) = local_file(app, CHECKED_FILE) {
        let _ = std::fs::write(f, now.to_string());
    }
    Ok(info)
}

/// Look for a newer version now: None when this one is the newest.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> CmdResult<Option<UpdateInfo>> {
    check(&app).await.map_err(|e| format!("{e:#}"))
}

/// Download the version found (unless that is done already), check its
/// signature, install it and restart. Progress comes as "update-progress"
/// events: [bytes so far, total or null].
#[tauri::command]
pub async fn update_install(app: AppHandle, updates: State<'_, Updates>) -> CmdResult<()> {
    let found = updates.found.lock().unwrap().clone();
    let waiting = updates.ready.lock().unwrap().clone();
    if let Some((update, path)) = waiting {
        if found.as_ref().is_none_or(|f| f.version == update.version) {
            updates.ready.lock().unwrap().take();
            return install(&app, update, path, false).map_err(|e| format!("{e:#}"));
        }
    }
    if updates.busy.swap(true, Ordering::SeqCst) {
        return Err("busy".into());
    }
    let result = async {
        let update = match found {
            Some(u) => u,
            None => {
                check(&app).await?;
                app.state::<Updates>()
                    .found
                    .lock()
                    .unwrap()
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("no-update"))?
            }
        };
        let mut got: u64 = 0;
        let progress = app.clone();
        let bytes = update
            .download(
                move |chunk, total| {
                    got += chunk as u64;
                    let _ = progress.emit("update-progress", (got, total));
                },
                || {},
            )
            .await?;
        before_install(&app);
        update.install(bytes)?;
        anyhow::Ok(())
    }
    .await;
    updates.busy.store(false, Ordering::SeqCst);
    result.map_err(|e| format!("{e:#}"))?;
    // Windows: the installer has taken over and this process is on its way out.
    // Elsewhere the new files are in place: start them.
    app.restart();
}

/// Settings → Updates: the version, where updates come from, the last check.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSource {
    pub current: String,
    pub address: String,
    /// Unix ms of the last successful check.
    pub checked: Option<i64>,
    /// A version downloaded and waiting to be installed by itself.
    pub ready: Option<String>,
}

#[tauri::command]
pub fn update_source(app: AppHandle, updates: State<'_, Updates>) -> UpdateSource {
    let checked = updates.checked.load(Ordering::SeqCst);
    UpdateSource {
        current: app.package_info().version.to_string(),
        address: address(),
        checked: (checked > 0).then_some(checked),
        ready: updates
            .ready
            .lock()
            .unwrap()
            .as_ref()
            .map(|(u, _)| u.version.clone()),
    }
}

/// The database whole in its file: the installer may end this process
/// without the usual goodbye.
fn before_install(app: &AppHandle) {
    app.state::<AppState>().db.checkpoint();
}

/// Install a downloaded package. `quiet`: the windows are in the tray, so the
/// new version starts there too; at quitting nothing starts again.
fn install(app: &AppHandle, update: Update, path: PathBuf, quiet: bool) -> anyhow::Result<()> {
    let st = app.state::<Updates>();
    if st.busy.swap(true, Ordering::SeqCst) {
        anyhow::bail!("busy");
    }
    let result = (|| {
        // `install` checks the signature again: the file waited on disk.
        let bytes = std::fs::read(&path)?;
        let _ = std::fs::remove_file(&path);
        let hidden = local_file(app, HIDDEN_FILE);
        if quiet {
            if let Some(f) = &hidden {
                let _ = std::fs::write(f, now_ms().to_string());
            }
        }
        before_install(app);
        let restart = quiet || !EXITING.load(Ordering::SeqCst);
        let done = update.restart_after_install(restart).install(bytes);
        if done.is_err() {
            if let Some(f) = &hidden {
                let _ = std::fs::remove_file(f);
            }
        }
        done?;
        anyhow::Ok(restart)
    })();
    st.busy.store(false, Ordering::SeqCst);
    // Windows does not get here: the installer has taken over.
    if result? {
        app.restart();
    }
    Ok(())
}

/// Set while the app is quitting: an update installed then starts nothing.
static EXITING: AtomicBool = AtomicBool::new(false);

/// The app is quitting: with "install by itself", a downloaded update goes in now.
pub fn on_exit(app: &AppHandle) {
    EXITING.store(true, Ordering::SeqCst);
    if app.state::<AppState>().store.settings().update_install != "auto" {
        return;
    }
    let waiting = app.state::<Updates>().ready.lock().unwrap().take();
    if let Some((update, path)) = waiting {
        if let Err(e) = install(app, update, path, false) {
            log::info!("update at exit: {e:#}");
        }
    }
}

/// Nobody is looking: every window is hidden (closed to the tray), or none is
/// made yet (started into the tray). A minimized window still counts as in
/// use: it would come back from the taskbar as a tray icon.
fn quiet(app: &AppHandle) -> bool {
    app.webview_windows()
        .values()
        .all(|w| !w.is_visible().unwrap_or(true))
}

/// Download the version found unless it is waiting already.
async fn fetch(app: &AppHandle) -> anyhow::Result<()> {
    let st = app.state::<Updates>();
    let Some(update) = st.found.lock().unwrap().clone() else {
        return Ok(());
    };
    let old = st.ready.lock().unwrap().clone();
    if let Some((u, path)) = &old {
        if u.version == update.version && path.exists() {
            return Ok(());
        }
    }
    if st.busy.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let result = async {
        let bytes = update.download(|_, _| {}, || {}).await?;
        let dir = &app.state::<AppState>().cache_dir;
        let path = dir.join(format!("update-{}.pkg", update.version));
        std::fs::write(&path, bytes)?;
        anyhow::Ok(path)
    }
    .await;
    st.busy.store(false, Ordering::SeqCst);
    let path = result?;
    if let Some((_, p)) = old {
        if p != path {
            let _ = std::fs::remove_file(p);
        }
    }
    *st.ready.lock().unwrap() = Some((update.clone(), path));
    let _ = app.emit("update-ready", &update.version);
    Ok(())
}

/// The new version came back by itself after an update installed in the tray:
/// it starts in the tray too. Read once, at the start.
pub fn restarted_hidden(local_dir: &std::path::Path) -> bool {
    let f = local_dir.join(HIDDEN_FILE);
    let Ok(text) = std::fs::read_to_string(&f) else {
        return false;
    };
    let _ = std::fs::remove_file(&f);
    // An old note (the install failed and the app was started by hand later)
    // must not hide the window.
    text.trim()
        .parse::<i64>()
        .is_ok_and(|at| (0..10 * 60 * 1000).contains(&(now_ms() - at)))
}

/// Checks on the chosen schedule; with "install by itself" also the download
/// and, at a quiet moment, the install. With "ask" the window is told and the
/// user decides.
pub fn start(app: &AppHandle) {
    // Packages left by an earlier run: the update object that goes with them
    // is gone, the next check downloads again.
    if let Ok(list) = std::fs::read_dir(&app.state::<AppState>().cache_dir) {
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("update-") && name.ends_with(".pkg") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    if let Some(at) = local_file(app, CHECKED_FILE)
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| t.trim().parse::<i64>().ok())
    {
        app.state::<Updates>().checked.store(at, Ordering::SeqCst);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        let mut told = String::new();
        let mut retry_at = 0;
        loop {
            tick(&app, &mut told, &mut retry_at).await;
            tokio::time::sleep(TICK).await;
        }
    });
}

async fn tick(app: &AppHandle, told: &mut String, retry_at: &mut i64) {
    let settings = app.state::<AppState>().store.settings();
    let Some(every) = period(&settings.update_check) else {
        return;
    };
    let now = now_ms();
    let last = app.state::<Updates>().checked.load(Ordering::SeqCst);
    // A clock set back would otherwise put the next check off for long.
    if (now - last >= every || now < last) && now >= *retry_at {
        match check(app).await {
            Ok(Some(info)) if info.version != *told => {
                told.clone_from(&info.version);
                let _ = app.emit("update-available", &info);
            }
            Ok(_) => {}
            Err(e) => {
                *retry_at = now + RETRY_MS;
                log::info!("update check: {e:#}");
            }
        }
    }
    if settings.update_install != "auto" {
        return;
    }
    if let Err(e) = fetch(app).await {
        log::info!("update download: {e:#}");
        return;
    }
    if !quiet(app) {
        return;
    }
    let waiting = app.state::<Updates>().ready.lock().unwrap().take();
    if let Some((update, path)) = waiting {
        if let Err(e) = install(app, update, path, true) {
            log::info!("update install: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods() {
        assert_eq!(period("daily"), Some(DAY_MS));
        assert_eq!(period("weekly"), Some(7 * DAY_MS));
        assert_eq!(period("never"), None);
        // Anything unknown (an empty or hand-edited value): daily, the default.
        assert_eq!(period(""), Some(DAY_MS));
    }

    #[test]
    fn hidden_note_only_when_fresh() {
        let dir = std::env::temp_dir().join(format!("vistivka-upd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!restarted_hidden(&dir));
        std::fs::write(dir.join(HIDDEN_FILE), now_ms().to_string()).unwrap();
        assert!(restarted_hidden(&dir));
        // Read once: the note is gone.
        assert!(!restarted_hidden(&dir));
        std::fs::write(dir.join(HIDDEN_FILE), (now_ms() - 3600 * 1000).to_string()).unwrap();
        assert!(!restarted_hidden(&dir));
        assert!(!dir.join(HIDDEN_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_address() {
        if option_env!("VISTIVKA_UPDATE_URL").is_none()
            && std::env::var("VISTIVKA_UPDATE_URL").is_err()
        {
            assert_eq!(address(), RELEASES);
        }
    }
}
