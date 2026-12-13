//! System tray icon with unread counter; on Windows the swallow turns orange
//! with unread mail and flaps its wings while the window is closed.

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::{i18n, AppState};

const TRAY_ID: &str = "main";

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let lang = app.state::<AppState>().lang();
    let open = MenuItem::with_id(app, "open", i18n::t(&lang, "trayOpen"), true, None::<&str>)?;
    let refresh = MenuItem::with_id(
        app,
        "refresh",
        i18n::t(&lang, "trayRefresh"),
        true,
        None::<&str>,
    )?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", i18n::t(&lang, "trayQuit"), true, None::<&str>)?;
    Menu::with_items(app, &[&open, &refresh, &sep, &quit])
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_menu(app)?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Vistivka")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "refresh" => {
                app.state::<crate::AppState>().store.ask_keychain_again();
                let app = app.clone();
                tauri::async_runtime::spawn(async move { crate::sync::sync_all(&app).await });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    #[cfg(windows)]
    tauri::async_runtime::spawn(flap::run(app.clone()));
    Ok(())
}

pub fn rebuild_menu(app: &AppHandle) {
    if let (Some(tray), Ok(menu)) = (app.tray_by_id(TRAY_ID), build_menu(app)) {
        let _ = tray.set_menu(Some(menu));
    }
}

pub fn set_unread(app: &AppHandle, n: u32) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let tip = if n > 0 {
            format!("Vistivka — {n}")
        } else {
            "Vistivka".to_string()
        };
        let _ = tray.set_tooltip(Some(tip));
    }
    #[cfg(windows)]
    flap::set(
        n > 0,
        app.state::<AppState>().store.settings().tray_animation,
    );
    #[cfg(not(target_os = "windows"))]
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_badge_count(if n > 0 { Some(n as i64) } else { None });
    }
}

pub fn show_main(app: &AppHandle) {
    match app.get_webview_window("main") {
        Some(w) => {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
        // Started into the tray: the window is made now and shows itself when drawn.
        None => {
            app.state::<crate::AppState>()
                .start_hidden
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if let Err(e) = crate::build_main(app) {
                log::error!("main window: {e}");
            }
        }
    }
    window_changed();
}

/// Whether there is a tray to hide into. On Linux the icon needs a
/// StatusNotifier host, which plain GNOME lacks without the AppIndicator
/// extension; then a window "closed to the tray" could not be brought back.
pub fn available() -> bool {
    #[cfg(target_os = "linux")]
    {
        static HOST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *HOST.get_or_init(|| {
            std::process::Command::new("dbus-send")
                .args([
                    "--session",
                    "--dest=org.freedesktop.DBus",
                    "--type=method_call",
                    "--print-reply",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus.NameHasOwner",
                    "string:org.kde.StatusNotifierWatcher",
                ])
                .output()
                .map(|o| !o.status.success() || String::from_utf8_lossy(&o.stdout).contains("true"))
                // No dbus-send to ask: as before.
                .unwrap_or(true)
        })
    }
    #[cfg(not(target_os = "linux"))]
    true
}

/// The main window was shown or hidden: the tray icon may need to change.
pub fn window_changed() {
    #[cfg(windows)]
    flap::wake();
}

/// Unread mail turns the tray swallow orange; while the window is closed to
/// the tray or minimized it also flaps: a couple of beats, a rest, again.
#[cfg(windows)]
mod flap {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tauri::image::Image;
    use tauri::{AppHandle, Manager};
    use tokio::sync::Notify;

    use super::TRAY_ID;

    /// Frames from scripts/tray-frames.py: raw 32×32 RGBA, wings up first.
    const FRAMES: [&[u8]; 8] = [
        include_bytes!("../icons/tray/unread-0.rgba"),
        include_bytes!("../icons/tray/unread-1.rgba"),
        include_bytes!("../icons/tray/unread-2.rgba"),
        include_bytes!("../icons/tray/unread-3.rgba"),
        include_bytes!("../icons/tray/unread-4.rgba"),
        include_bytes!("../icons/tray/unread-5.rgba"),
        include_bytes!("../icons/tray/unread-6.rgba"),
        include_bytes!("../icons/tray/unread-7.rgba"),
    ];
    const SIZE: u32 = 32;
    const FRAME: Duration = Duration::from_millis(80);
    const BEATS: usize = 2;
    const REST: Duration = Duration::from_millis(2200);
    /// With the window open, how often to look whether it was hidden.
    const WATCH: Duration = Duration::from_millis(1500);

    static UNREAD: AtomicBool = AtomicBool::new(false);
    static ANIMATE: AtomicBool = AtomicBool::new(true);
    static WAKE: Notify = Notify::const_new();

    pub fn set(unread: bool, animate: bool) {
        let a = UNREAD.swap(unread, Ordering::SeqCst) != unread;
        let b = ANIMATE.swap(animate, Ordering::SeqCst) != animate;
        if a || b {
            WAKE.notify_one();
        }
    }

    /// The main window was shown or hidden.
    pub fn wake() {
        WAKE.notify_one();
    }

    /// Flapping is for when the user cannot see the mail list.
    fn window_hidden(app: &AppHandle) -> bool {
        match app.get_webview_window("main") {
            Some(w) => !w.is_visible().unwrap_or(true) || w.is_minimized().unwrap_or(false),
            None => true,
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Icon {
        Usual,
        Frame(usize),
    }

    struct Tray {
        app: AppHandle,
        shown: Option<Icon>,
    }

    impl Tray {
        fn put(&mut self, icon: Icon) {
            if self.shown == Some(icon) {
                return;
            }
            let Some(tray) = self.app.tray_by_id(TRAY_ID) else {
                return;
            };
            let ok = match icon {
                Icon::Usual => match self.app.default_window_icon() {
                    Some(i) => tray.set_icon(Some(i.clone())).is_ok(),
                    None => false,
                },
                Icon::Frame(n) => tray
                    .set_icon(Some(Image::new(FRAMES[n], SIZE, SIZE)))
                    .is_ok(),
            };
            if ok {
                self.shown = Some(icon);
            }
        }
    }

    fn unread() -> bool {
        UNREAD.load(Ordering::SeqCst)
    }

    pub async fn run(app: AppHandle) {
        let mut tray = Tray {
            app: app.clone(),
            shown: None,
        };
        loop {
            if !unread() {
                tray.put(Icon::Usual);
                WAKE.notified().await;
                continue;
            }
            if !ANIMATE.load(Ordering::SeqCst) || !window_hidden(&app) {
                // Orange and still; the window may get hidden any moment.
                tray.put(Icon::Frame(0));
                tokio::select! {
                    _ = tokio::time::sleep(WATCH) => {}
                    _ = WAKE.notified() => {}
                }
                continue;
            }
            'beats: for _ in 0..BEATS {
                for n in (1..FRAMES.len()).chain(std::iter::once(0)) {
                    if !unread() || !ANIMATE.load(Ordering::SeqCst) {
                        break 'beats;
                    }
                    tray.put(Icon::Frame(n));
                    tokio::time::sleep(FRAME).await;
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(REST) => {}
                _ = WAKE.notified() => {}
            }
        }
    }
}
