//! Vistivka — cross-platform email client (Tauri 2 backend).

mod ai;
mod autoconfig;
mod autostart;
mod calendar;
mod commands;
mod contacts;
mod data;
mod datafile;
mod dav;
mod db;
mod doctext;
mod drafts;
mod files;
mod i18n;
mod ics;
mod idle;
mod imap;
mod journal;
mod linux;
mod mailhome;
mod mailparse;
mod mbox;
mod mcp;
mod mcp_auth;
mod mcp_clients;
mod models;
mod net;
mod notify;
mod oauth;
mod offline;
mod openpgp;
mod outbox;
mod pgpmail;
mod print;
mod relay;
mod search;
mod smtp;
mod store;
mod sync;
mod templates;
mod transfer;
mod tray;
mod updates;
mod utf7;
mod vault;
mod vcard;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use tauri::{Manager, WindowEvent};

use crate::models::{ComposeInit, SyncStatus};

pub struct AppState {
    pub db: db::Db,
    /// Where the mail cache is: the data folder or this computer's own.
    pub mail: mailhome::MailHome,
    pub store: store::Store,
    pub pool: imap::Pool,
    /// Browser sign-ins in progress.
    pub oauth: oauth::Flows,
    /// Push-mail (IMAP IDLE) connections.
    pub idle: idle::Watchers,
    pub status: Mutex<HashMap<String, SyncStatus>>,
    pub compose: Mutex<HashMap<String, ComposeInit>>,
    pub active_folder: Mutex<Option<(String, String)>>,
    pub sync_wake: tokio::sync::Notify,
    pub lang: RwLock<String>,
    pub cache_dir: PathBuf,
    /// Started by the system with `--hidden`: the first "page ready" keeps
    /// the window in the tray.
    pub start_hidden: std::sync::atomic::AtomicBool,
    /// WebView2 arguments chosen at startup. Every window must use the same ones:
    /// they share one browser process.
    pub browser_args: String,
    /// Access for AI programs over MCP.
    pub mcp: mcp::Server,
    /// The address book.
    pub contacts: contacts::Contacts,
    pub calendars: calendar::Calendars,
    /// OpenPGP keys and the passwords known this session.
    pub pgp: pgpmail::Pgp,
}

/// Tauri's default WebView2 arguments, plus software rendering unless the user
/// turned hardware acceleration on (the GPU process alone costs ~100 MB).
fn webview_args(hardware_acceleration: bool) -> String {
    let mut args = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
    if !hardware_acceleration {
        args.push_str(" --disable-gpu");
    }
    args
}

/// Applies the shared WebView2 arguments to a window builder (Windows only).
pub fn with_browser_args<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: tauri::WebviewWindowBuilder<'a, R, M>,
    _args: &str,
) -> tauri::WebviewWindowBuilder<'a, R, M> {
    #[cfg(windows)]
    let builder = builder.additional_browser_args(_args);
    builder
}

impl AppState {
    pub fn lang(&self) -> String {
        self.lang.read().unwrap().clone()
    }

    /// Password or OAuth token source for an account's IMAP/SMTP sign-in.
    pub fn auth(&self, acc: &models::Account) -> anyhow::Result<oauth::Auth> {
        oauth::auth_for(&self.store, acc)
    }
}

/// A window's first size, kept within the screen: the usual size is cut off
/// by a laptop's 1366×768 or a small virtual screen otherwise. Wayland names no
/// primary screen and reports the whole screen as free, so the margins leave
/// room for a panel and the system's title bar.
pub fn fit_screen(app: &tauri::AppHandle, width: f64, height: f64) -> (f64, f64) {
    let monitor = app
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| app.available_monitors().ok()?.into_iter().next());
    let Some(m) = monitor else {
        return (width, height);
    };
    let area = m.work_area().size;
    let scale = m.scale_factor();
    (
        width.min((area.width as f64 / scale * 0.94).floor()),
        height.min((area.height as f64 / scale * 0.88).floor()),
    )
}

/// The main window is declared in tauri.conf.json with "create": false and
/// built here, so it gets the same WebView2 arguments as compose windows. It
/// shows itself once its page is drawn.
pub fn build_main(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let mut main_cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .cloned()
        .ok_or("main window config missing")?;
    (main_cfg.width, main_cfg.height) = fit_screen(app, main_cfg.width, main_cfg.height);
    let args = app.state::<AppState>().browser_args.clone();
    with_browser_args(
        tauri::WebviewWindowBuilder::from_config(app, &main_cfg)?,
        &args,
    )
    .build()?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // `vistivka --mcp`: only the bridge for AI programs, no window.
    if std::env::args().skip(1).any(|a| a == "--mcp") {
        mcp::bridge();
        return;
    }
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    #[cfg(target_os = "linux")]
    linux::identify();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // Started again to be in the tray (by the MCP bridge, at login): it is.
            if !args.iter().any(|a| a == autostart::HIDDEN) {
                tray::show_main(app)
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Updates::default())
        .setup(|app| {
            // This computer only: WebView data, where the data folder is, and a
            // mail cache while the data folder's is used by another computer.
            let local_dir = app.path().app_local_data_dir()?;
            // The data folder unless the user chose another: accounts, settings,
            // sealed passwords, mail.
            let default_dir = app.path().app_config_dir()?;
            let cache_dir = app.path().app_cache_dir()?;
            std::fs::create_dir_all(&local_dir)?;
            std::fs::create_dir_all(&cache_dir)?;
            autostart::note_restarted_hidden(updates::restarted_hidden(&local_dir));
            let _ = std::fs::remove_dir_all(cache_dir.join("attachments"));

            let store = store::Store::load(
                store::data_dir(&local_dir, &default_dir),
                default_dir,
                local_dir.clone(),
                app.config().identifier.clone(),
            );
            let mail = mailhome::MailHome::new(&local_dir);
            let db_path = mail.place(&store.dir());
            let db = match db::Db::open_or_reset(&db_path) {
                Ok(db) => db,
                // The data folder's file cannot be opened (no access, the drive
                // is gone): a cache of this computer's own instead.
                Err(_) if db_path != mail.local_db() => db::Db::open_or_reset(&mail.fall_back())?,
                Err(e) => return Err(e.into()),
            };
            let browser_args = webview_args(store.settings().hardware_acceleration);
            app.manage(AppState {
                db,
                mail,
                store,
                pool: imap::Pool::default(),
                oauth: oauth::Flows::default(),
                idle: idle::Watchers::default(),
                status: Mutex::new(HashMap::new()),
                compose: Mutex::new(HashMap::new()),
                active_folder: Mutex::new(None),
                sync_wake: tokio::sync::Notify::new(),
                lang: RwLock::new("en".into()),
                cache_dir,
                browser_args: browser_args.clone(),
                start_hidden: std::sync::atomic::AtomicBool::new(autostart::started_hidden()),
                mcp: mcp::Server::default(),
                contacts: contacts::Contacts::default(),
                calendars: calendar::Calendars::default(),
                pgp: pgpmail::Pgp::default(),
            });

            // Started into the tray: no window (and no WebView) until it is opened.
            if !autostart::started_hidden() {
                build_main(app.handle())?;
            }

            data::tidy(app.handle(), &[]);
            autostart::follow_exe(app.handle());
            tray::create(app.handle())?;
            notify::init(app.handle());
            sync::update_unread_badge(app.handle());

            // The page shows the window once rendered; this is a safety net
            // (not when the system started us into the tray).
            let handle = app.handle().clone();
            let hidden = autostart::started_hidden();
            tauri::async_runtime::spawn(async move {
                if hidden {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
                if let Some(w) = handle.get_webview_window("main") {
                    if !w.is_visible().unwrap_or(true) {
                        let _ = w.show();
                    }
                }
            });

            offline::spawn_index(app.handle().clone());
            ai::spawn_digest(app.handle().clone());
            updates::start(app.handle());
            contacts::start(app.handle());
            calendar::start(app.handle());
            sync::spawn_scheduler(app.handle().clone());
            idle::reconcile(app.handle());
            outbox::spawn_retry(app.handle().clone());
            drafts::clean_files(app.handle());
            data::spawn_watch(app.handle().clone());
            // Reading the key can wait on a locked KDE wallet or GNOME keyring and its prompt:
            // not here, where the tray and the window wait for the start to finish.
            let handle = app.handle().clone();
            std::thread::spawn(move || mcp::apply(&handle));
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                // Without a tray to come back from (GNOME without AppIndicator) it closes.
                if window.state::<AppState>().store.settings().close_to_tray && tray::available() {
                    api.prevent_close();
                    let _ = window.hide();
                    tray::window_changed();
                }
            }
            WindowEvent::Resized(_) if window.label() == "main" => {
                // Minimized: to the tray instead of the taskbar, if so chosen.
                if window.is_minimized().unwrap_or(false)
                    && window.state::<AppState>().store.settings().minimize_to_tray
                    && tray::available()
                {
                    let _ = window.hide();
                }
                tray::window_changed();
            }
            WindowEvent::Focused(_) if window.label() == "main" => tray::window_changed(),
            WindowEvent::Destroyed => {
                window
                    .state::<AppState>()
                    .compose
                    .lock()
                    .unwrap()
                    .remove(window.label());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::platform,
            templates::template_save,
            templates::template_delete,
            templates::open_settings,
            ai::ai_reply,
            ai::ai_write,
            ai::ai_ask,
            ai::ai_notes,
            files::message_files,
            ai::ai_digest_now,
            ai::ai_notes_drop,
            ai::ai_chats,
            ai::ai_chat,
            ai::ai_chat_drop,
            updates::update_check,
            updates::update_install,
            updates::update_source,
            contacts::contacts_list,
            contacts::contact_save,
            contacts::contacts_delete,
            contacts::contacts_import,
            contacts::contacts_export,
            contacts::carddav_discover,
            contacts::carddav_add,
            contacts::carddav_remove,
            contacts::contacts_sync,
            calendar::calendar_list,
            calendar::calendar_range,
            calendar::event_get,
            calendar::event_save,
            calendar::event_delete,
            calendar::calendar_set,
            calendar::calendar_import,
            calendar::calendar_export,
            calendar::invite_get,
            calendar::invite_answer,
            calendar::caldav_discover,
            calendar::caldav_add,
            calendar::caldav_remove,
            calendar::calendar_sync,
            pgpmail::pgp_keys,
            pgpmail::pgp_settings,
            pgpmail::pgp_generate,
            pgpmail::pgp_import,
            pgpmail::pgp_unlock,
            pgpmail::pgp_delete,
            pgpmail::pgp_public,
            pgpmail::pgp_export,
            pgpmail::pgp_lookup,
            pgpmail::pgp_compose,
            pgpmail::pgp_open,
            ai::ai_note_delete,
            journal::ai_log_list,
            journal::ai_log_for,
            journal::ai_log_letter,
            journal::ai_log_undo,
            journal::ai_log_delete,
            calendar::calendar_search,
            ai::ai_rule_test,
            ai::ai_rule_run,
            ai::labels_set,
            ai::label_counts,
            mcp::mcp_status,
            mcp::mcp_token,
            mcp::mcp_activity,
            mcp::mcp_save_dir,
            mcp_auth::mcp_grants,
            mcp_auth::mcp_revoke,
            mcp_clients::mcp_clients,
            mcp_clients::mcp_client_connect,
            mcp::mcp_asks,
            mcp::mcp_answer,
            drafts::draft_save,
            drafts::draft_discard,
            drafts::draft_unshare,
            drafts::drafts_waiting,
            drafts::draft_open_waiting,
            search::search_server,
            search::messages_by_ids,
            autostart::autostart_get,
            autostart::autostart_set,
            autostart::main_ready,
            transfer::transfer_export,
            transfer::transfer_open,
            transfer::transfer_import,
            transfer::foreign_scan,
            transfer::foreign_scan_folder,
            transfer::foreign_import,
            transfer::transfer_status,
            transfer::transfer_cancel,
            transfer::transfer_reveal,
            transfer::mail_export,
            transfer::mail_import_pick,
            transfer::mail_import,
            data::data_info,
            data::data_open,
            data::data_choose,
            data::data_use,
            data::master_set,
            data::master_unlock,
            data::master_reset,
            commands::set_ui_language,
            commands::app_quit,
            commands::open_external,
            commands::settings_get,
            commands::settings_set,
            commands::accounts_list,
            commands::account_save,
            commands::account_delete,
            commands::account_cache_size,
            commands::account_clear_cache,
            relay::secret_set,
            relay::secrets_known,
            relay::channel_test,
            relay::telegram_chats,
            relay::ai_test,
            relay::ai_models,
            relay::relay_status,
            commands::account_test,
            commands::account_autoconfig,
            commands::oauth_info,
            commands::oauth_begin,
            commands::oauth_complete,
            commands::oauth_cancel,
            commands::account_set_default,
            commands::account_trust_sender,
            commands::accounts_reorder,
            commands::folders_list,
            commands::messages_list,
            commands::history,
            commands::contacts_search,
            commands::sync_status,
            commands::sync_all,
            commands::sync_account,
            commands::folder_mark_read,
            commands::folder_empty,
            commands::message_source,
            commands::message_headers,
            commands::message_save_eml,
            commands::message_save_pdf,
            commands::sender_block,
            commands::sync_folder,
            commands::load_older,
            commands::message_get,
            commands::attachment_save,
            commands::attachment_open,
            commands::messages_set_seen,
            commands::messages_set_flagged,
            commands::messages_archive,
            commands::messages_delete,
            commands::messages_spam,
            commands::messages_move,
            commands::compose_open,
            commands::compose_init,
            commands::compose_pick_files,
            commands::compose_send,
            commands::outbox_list,
            commands::outbox_delete,
            commands::outbox_send,
            commands::notify_test,
        ])
        .build(tauri::generate_context!())
        .expect("error while running Vistivka")
        .run(|app, event| match event {
            // Started into the tray, the main window not made yet: closing a
            // compose or print window must not end the app (only "Quit" does).
            tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } if app
                .state::<AppState>()
                .start_hidden
                .load(std::sync::atomic::Ordering::SeqCst)
                && app.get_webview_window("main").is_none() =>
            {
                api.prevent_exit();
            }
            tauri::RunEvent::Exit => {
                // The database file whole on its own, and the folder's mail free
                // for another computer.
                let st = app.state::<AppState>();
                st.db.checkpoint();
                st.mail.release();
                // "Install by itself": a downloaded update goes in now.
                updates::on_exit(app);
            }
            _ => {}
        });
}
