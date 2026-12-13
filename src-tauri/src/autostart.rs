//! Start with the system. This belongs to the computer, not to the data folder
//! (which may be shared), so it lives where the system keeps it: on Windows
//! the HKCU "Run" key, on Linux an XDG autostart entry, on macOS a LaunchAgent.
//! `--hidden` starts the app in the tray without showing the window.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use serde::Serialize;
use tauri::{AppHandle, Manager};

/// The argument that keeps the window hidden at start.
pub const HIDDEN: &str = "--hidden";

type CmdResult<T> = Result<T, String>;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Autostart {
    pub on: bool,
    /// Start in the tray, without the window.
    pub hidden: bool,
}

/// The name of the entry: the product for the real app, the identifier for
/// test copies, so they never touch each other's entries.
fn entry_name(app: &AppHandle) -> String {
    let id = &app.config().identifier;
    if id == "io.github.vistivka.Vistivka" {
        "Vistivka".into()
    } else {
        id.clone()
    }
}

/// The program the entry starts. An AppImage runs from a temporary folder of
/// its own each time: the entry names the AppImage file instead.
fn exe() -> Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return Ok(crate::linux::program()?);
    }
    Ok(std::env::current_exe()?)
}

/// What the entry says, read back: on, hidden, and the program it starts.
/// Windows' Run key holds a command line; the other systems keep a file.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_command(cmd: &str) -> (PathBuf, bool) {
    let cmd = cmd.trim();
    let (path, rest) = match cmd.strip_prefix('"') {
        Some(r) => match r.split_once('"') {
            Some((p, rest)) => (p, rest),
            None => (r, ""),
        },
        None => cmd.split_once(' ').unwrap_or((cmd, "")),
    };
    (
        PathBuf::from(path),
        rest.split_whitespace().any(|a| a == HIDDEN),
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
fn command(exe: &Path, hidden: bool) -> String {
    let mut s = format!("\"{}\"", exe.display());
    if hidden {
        s.push(' ');
        s.push_str(HIDDEN);
    }
    s
}

// ---- Windows ---------------------------------------------------------------

#[cfg(windows)]
mod sys {
    use super::*;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where Task Manager → Startup apps records "Disabled".
    const APPROVED: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    pub fn read(name: &str) -> Option<(PathBuf, bool)> {
        let run = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(RUN, KEY_READ)
            .ok()?;
        let cmd: String = run.get_value(name).ok()?;
        // Turned off in Task Manager: the entry stays but does not run.
        if let Ok(approved) =
            RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(APPROVED, KEY_READ)
        {
            if let Ok(v) = approved.get_raw_value(name) {
                if v.bytes.first().is_some_and(|b| b % 2 == 1) {
                    return None;
                }
            }
        }
        Some(parse_command(&cmd))
    }

    pub fn write(name: &str, cmd: Option<&str>) -> Result<()> {
        let (run, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
        match cmd {
            Some(c) => run.set_value(name, &c.to_string())?,
            None => {
                let _ = run.delete_value(name);
            }
        }
        // A "Disabled" mark from Task Manager would keep it off: our switch wins.
        if let Ok(approved) =
            RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(APPROVED, KEY_SET_VALUE)
        {
            let _ = approved.delete_value(name);
        }
        Ok(())
    }
}

// ---- Linux and macOS: a file ------------------------------------------------

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("HOME is not set"))
}

/// ~/.config/autostart/<name>.desktop
#[allow(dead_code)]
fn desktop_file(name: &str) -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => home()?.join(".config"),
    };
    Ok(base
        .join("autostart")
        .join(format!("{}.desktop", name.replace(' ', "-"))))
}

#[allow(dead_code)]
fn desktop_entry(exe: &Path, hidden: bool) -> String {
    let mut exec = crate::linux::exec_arg(&exe.to_string_lossy());
    if hidden {
        exec.push(' ');
        exec.push_str(HIDDEN);
    }
    let mut lines = vec![
        "[Desktop Entry]".to_string(),
        "Type=Application".into(),
        "Name=Vistivka".into(),
        "Comment=Email".into(),
        format!("Exec={exec}"),
    ];
    if cfg!(target_os = "linux") {
        if let Ok(icon) = crate::linux::icon_file() {
            lines.push(format!("Icon={}", icon.display()));
        }
    }
    lines.extend([
        "Terminal=false".into(),
        "X-GNOME-Autostart-enabled=true".into(),
        String::new(),
    ]);
    lines.join("\n")
}

#[allow(dead_code)]
fn read_desktop(text: &str) -> Option<(PathBuf, bool)> {
    let mut exec = None;
    for line in text.lines() {
        let line = line.trim();
        if line.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
            || line.eq_ignore_ascii_case("Hidden=true")
        {
            return None;
        }
        if let Some(v) = line.strip_prefix("Exec=") {
            let args = crate::linux::exec_args(v);
            exec = args
                .first()
                .map(|p| (PathBuf::from(p), args.iter().skip(1).any(|a| a == HIDDEN)));
        }
    }
    exec
}

/// ~/Library/LaunchAgents/<id>.plist
#[allow(dead_code)]
fn plist_file(app_id: &str) -> Result<PathBuf> {
    Ok(home()?
        .join("Library/LaunchAgents")
        .join(format!("{app_id}.plist")))
}

#[allow(dead_code)]
fn plist(app_id: &str, exe: &Path, hidden: bool) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut args = format!("    <string>{}</string>\n", esc(&exe.display().to_string()));
    if hidden {
        args.push_str(&format!("    <string>{HIDDEN}</string>\n"));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{}</string>\n  <key>ProgramArguments</key>\n  <array>\n{args}  </array>\n  <key>RunAtLoad</key>\n  <true/>\n</dict>\n</plist>\n",
        esc(app_id)
    )
}

#[allow(dead_code)]
fn read_plist(text: &str) -> Option<(PathBuf, bool)> {
    let strings: Vec<&str> = text
        .split("<string>")
        .skip(1)
        .filter_map(|s| s.split_once("</string>").map(|(v, _)| v))
        .collect();
    // Label, then the program and its arguments.
    let program = strings.get(1)?;
    let unesc = |s: &str| {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&")
    };
    Some((
        PathBuf::from(unesc(program)),
        strings.iter().skip(2).any(|a| *a == HIDDEN),
    ))
}

#[cfg(not(windows))]
mod sys {
    use super::*;

    fn file(app: &AppHandle) -> Result<PathBuf> {
        if cfg!(target_os = "macos") {
            plist_file(&app.config().identifier)
        } else {
            desktop_file(&entry_name(app))
        }
    }

    pub fn read_app(app: &AppHandle) -> Option<(PathBuf, bool)> {
        let text = std::fs::read_to_string(file(app).ok()?).ok()?;
        if cfg!(target_os = "macos") {
            read_plist(&text)
        } else {
            read_desktop(&text)
        }
    }

    pub fn write_app(app: &AppHandle, on: Option<(&Path, bool)>) -> Result<()> {
        let path = file(app)?;
        match on {
            Some((exe, hidden)) => {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let text = if cfg!(target_os = "macos") {
                    plist(&app.config().identifier, exe, hidden)
                } else {
                    desktop_entry(exe, hidden)
                };
                crate::linux::write_if_changed(&path, text.as_bytes())?;
            }
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
        Ok(())
    }
}

fn read(app: &AppHandle) -> Option<(PathBuf, bool)> {
    #[cfg(windows)]
    return sys::read(&entry_name(app));
    #[cfg(not(windows))]
    return sys::read_app(app);
}

fn write(app: &AppHandle, on: Option<bool>) -> Result<()> {
    let exe = exe()?;
    #[cfg(windows)]
    return sys::write(
        &entry_name(app),
        on.map(|hidden| command(&exe, hidden)).as_deref(),
    );
    #[cfg(not(windows))]
    return sys::write_app(app, on.map(|hidden| (exe.as_path(), hidden)));
}

pub fn state(app: &AppHandle) -> Autostart {
    match read(app) {
        Some((_, hidden)) => Autostart { on: true, hidden },
        None => Autostart::default(),
    }
}

/// The app was moved (or rebuilt elsewhere): the entry follows it.
pub fn follow_exe(app: &AppHandle) {
    if let (Some((path, hidden)), Ok(me)) = (read(app), exe()) {
        if path != me {
            let _ = write(app, Some(hidden));
        }
    }
}

#[tauri::command]
pub fn autostart_get(app: AppHandle) -> Autostart {
    state(&app)
}

#[tauri::command]
pub fn autostart_set(app: AppHandle, on: bool, hidden: bool) -> CmdResult<Autostart> {
    write(&app, on.then_some(hidden)).map_err(|e| format!("{e:#}"))?;
    Ok(state(&app))
}

/// Brought back by an update installed while the windows were in the tray.
static RESTARTED_HIDDEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Called once at the start, before anything asks [`started_hidden`].
pub fn note_restarted_hidden(yes: bool) {
    let _ = RESTARTED_HIDDEN.set(yes);
}

/// Started with `--hidden` (by the system at sign-in), or brought back by an
/// update installed in the tray: stay in the tray.
pub fn started_hidden() -> bool {
    RESTARTED_HIDDEN.get().copied().unwrap_or(false)
        || std::env::args().skip(1).any(|a| a == HIDDEN)
}

/// The page is drawn: show the window, unless the app started in the tray.
#[tauri::command]
pub fn main_ready(app: AppHandle) {
    let st = app.state::<crate::AppState>();
    if st
        .start_hidden
        .swap(false, std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_read_back() {
        let exe = PathBuf::from(r"C:\Program Files\Vistivka\vistivka.exe");
        assert_eq!(
            command(&exe, true),
            r#""C:\Program Files\Vistivka\vistivka.exe" --hidden"#
        );
        assert_eq!(parse_command(&command(&exe, true)), (exe.clone(), true));
        assert_eq!(parse_command(&command(&exe, false)), (exe.clone(), false));
        assert_eq!(
            parse_command("/usr/bin/vistivka --hidden"),
            (PathBuf::from("/usr/bin/vistivka"), true)
        );
    }

    #[test]
    fn desktop_and_plist_read_back() {
        let exe = PathBuf::from("/opt/Vistivka & Co/vistivka");
        assert_eq!(
            read_desktop(&desktop_entry(&exe, true)),
            Some((exe.clone(), true))
        );
        let odd = PathBuf::from("/home/me/My $Apps/Vistivka.AppImage");
        assert_eq!(
            read_desktop(&desktop_entry(&odd, false)),
            Some((odd, false))
        );
        assert_eq!(
            read_desktop("[Desktop Entry]\nExec=x\nX-GNOME-Autostart-enabled=false\n"),
            None
        );
        let p = plist("io.github.vistivka.Vistivka", &exe, false);
        assert!(p.contains("&amp;"));
        assert_eq!(read_plist(&p), Some((exe.clone(), false)));
        assert_eq!(
            read_plist(&plist("io.github.vistivka.Vistivka", &exe, true)),
            Some((exe, true))
        );
    }
}
