//! Desktop notifications.
//!
//! On Windows a toast is shown under the app's own AppUserModelID, registered
//! for the current user with the name "Vistivka" and the swallow icon. Without
//! that, a copy started outside an installer would post its toasts as
//! "Windows PowerShell", which is easy to miss. Clicking a toast opens the
//! main window.

use tauri::AppHandle;

/// Make the app known to the notification system; call once at startup.
pub fn init(app: &AppHandle) {
    #[cfg(windows)]
    if let Err(e) = win::register(app) {
        log::warn!("notifications: {e:#}");
    }
    #[cfg(not(windows))]
    let _ = app;
}

pub fn show(app: &AppHandle, title: &str, body: &str) {
    #[cfg(windows)]
    if let Err(e) = win::show(app, title, body) {
        log::warn!("notification: {e:#}");
    }
    // The plugin names the program by its file ("vistivka") and finds no icon for it: the desktop
    // entry linux.rs keeps gives the notification server our name and the swallow.
    #[cfg(target_os = "linux")]
    {
        let _ = app;
        let mut n = notify_rust::Notification::new();
        n.appname("Vistivka")
            .summary(title)
            .body(body)
            .hint(notify_rust::Hint::DesktopEntry(crate::linux::APP_ID.into()));
        if let Ok(icon) = crate::linux::icon_file() {
            n.icon(&icon.to_string_lossy());
        }
        // A blocking D-Bus call: off the async workers that report new mail.
        std::thread::spawn(move || {
            if let Err(e) = n.show() {
                log::warn!("notification: {e}");
            }
        });
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        use tauri_plugin_notification::NotificationExt;
        let _ = app.notification().builder().title(title).body(body).show();
    }
}

/// Something waits for the user's answer in the window. Where a program may not
/// bring its own window to the front (Linux, Wayland above all), a notice says so.
pub fn attention(app: &AppHandle, client: &str) {
    #[cfg(target_os = "linux")]
    {
        use tauri::Manager;
        let lang = app.state::<crate::AppState>().lang.read().unwrap().clone();
        show(
            app,
            "Vistivka",
            &crate::i18n::t(&lang, "mcpWaiting").replace("{client}", client),
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (app, client);
}

#[cfg(windows)]
mod win {
    use anyhow::Result;
    use tauri::{AppHandle, Manager};
    use tauri_winrt_notification::{Sound, Toast};
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const ICON: &[u8] = include_bytes!("../icons/128x128.png");

    fn aumid(app: &AppHandle) -> String {
        app.config().identifier.clone()
    }

    /// HKCU\Software\Classes\AppUserModelId\<id>: the name and icon Windows
    /// shows on our toasts and in Settings → Notifications.
    pub fn register(app: &AppHandle) -> Result<()> {
        let dir = app.path().app_local_data_dir()?;
        std::fs::create_dir_all(&dir)?;
        let icon = dir.join("notification.png");
        if std::fs::read(&icon).ok().as_deref() != Some(ICON) {
            std::fs::write(&icon, ICON)?;
        }
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(format!(r"Software\Classes\AppUserModelId\{}", aumid(app)))?;
        key.set_value("DisplayName", &"Vistivka")?;
        key.set_value("IconUri", &icon.to_string_lossy().to_string())?;
        Ok(())
    }

    pub fn show(app: &AppHandle, title: &str, body: &str) -> Result<()> {
        let handle = app.clone();
        Toast::new(&aumid(app))
            .title(title)
            .text1(body)
            .sound(Some(Sound::Mail))
            .on_activated(move |_| {
                crate::tray::show_main(&handle);
                Ok(())
            })
            .show()?;
        Ok(())
    }
}
