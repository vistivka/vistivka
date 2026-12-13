//! Linux desktops find a program's icon and name through its desktop entry.
//! The packages install theirs as Vistivka.desktop and the AppImage none, so
//! Vistivka keeps a hidden one (not in the menus) under its id, with its icon
//! beside it.

// The Exec line helpers also make (and test) the entry on other systems; the
// rest only runs on Linux.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};

/// Vistivka's id on the desktop: the windows' app id on Wayland, the hidden
/// entry's name. The same as the Tauri identifier and the form Flathub uses.
pub const APP_ID: &str = "io.github.vistivka.Vistivka";

const ICON: &[u8] = include_bytes!("../icons/128x128@2x.png");

/// Called before GTK starts. On Wayland the desktop finds a window's icon by
/// its app id in the entry of that name, once, when the window opens. Left
/// alone, the app id is the file name, "vistivka", which no entry has: KDE then
/// shows its generic Wayland icon in the title bar and the taskbar.
#[cfg(target_os = "linux")]
pub fn identify() {
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|v| v.is_empty()) {
        return;
    }
    glib::set_prgname(Some(APP_ID));
    if let Err(e) = desktop_entry() {
        eprintln!("desktop entry: {e}");
    }
}

/// The file the system should start: the AppImage itself, not the copy it
/// unpacks to a temporary folder for each run.
pub fn program() -> std::io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()) {
        Some(p) => Ok(PathBuf::from(p)),
        None => std::env::current_exe(),
    }
}

fn desktop_entry() -> std::io::Result<()> {
    let file = format!("applications/{APP_ID}.desktop");
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    if data_dirs
        .split(':')
        .any(|d| !d.is_empty() && PathBuf::from(d).join(&file).exists())
    {
        return Ok(());
    }
    let icon = icon_file()?;
    let entry = [
        "[Desktop Entry]".to_string(),
        "Type=Application".into(),
        "Name=Vistivka".into(),
        "Comment=Email".into(),
        format!("Exec={}", exec_arg(&program()?.to_string_lossy())),
        // A path, not a name: a new icon in the theme folder is seen only after
        // the desktop reads the folder again.
        format!("Icon={}", icon.display()),
        format!("StartupWMClass={APP_ID}"),
        "NoDisplay=true".into(),
        String::new(),
    ]
    .join("\n");
    // The AppImage may have moved since.
    write_if_changed(&data_home()?.join(&file), entry.as_bytes())
}

fn data_home() -> std::io::Result<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .ok_or_else(|| std::io::Error::other("no home folder"))
}

/// Vistivka's icon as a file for the desktop's entries: an AppImage has none
/// outside itself.
pub fn icon_file() -> std::io::Result<PathBuf> {
    let icon = data_home()?.join(format!("icons/hicolor/256x256/apps/{APP_ID}.png"));
    write_if_changed(&icon, ICON)?;
    Ok(icon)
}

pub fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, bytes)
}

/// One argument of an Exec line: quoted where the Desktop Entry spec asks,
/// then escaped once more as a desktop-file string.
pub fn exec_arg(arg: &str) -> String {
    let arg = arg.replace('%', "%%");
    let arg = if arg.is_empty() || arg.chars().any(|c| " \t\n\"'\\><~|&;$*?#()`".contains(c)) {
        let mut q = String::from("\"");
        for c in arg.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                q.push('\\');
            }
            q.push(c);
        }
        q.push('"');
        q
    } else {
        arg
    };
    arg.replace('\\', "\\\\").replace('\n', "\\n")
}

/// The arguments of an Exec line, as `exec_arg` wrote them.
pub fn exec_args(line: &str) -> Vec<String> {
    // The desktop-file string escapes first, then the Exec quoting.
    let mut text = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => text.push('\n'),
                Some('s') => text.push(' '),
                Some(other) => text.push(other),
                None => text.push('\\'),
            }
        } else {
            text.push(c);
        }
    }
    let mut args = Vec::new();
    let mut arg = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted => arg.extend(chars.next()),
            c if c.is_whitespace() && !quoted => {
                if started || !arg.is_empty() {
                    args.push(std::mem::take(&mut arg));
                    started = false;
                }
            }
            c => arg.push(c),
        }
    }
    if started || !arg.is_empty() {
        args.push(arg);
    }
    args.into_iter().map(|a| a.replace("%%", "%")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines_round_trip() {
        for path in [
            "/usr/bin/vistivka",
            "/home/a b/Vistivka.AppImage",
            r"/opt/x$y`z\w/100%",
        ] {
            let line = format!("{} --hidden", exec_arg(path));
            assert_eq!(
                exec_args(&line),
                vec![path.to_string(), "--hidden".into()],
                "{line}"
            );
        }
        assert_eq!(exec_arg("/home/a b/V.AppImage"), "\"/home/a b/V.AppImage\"");
        // `$` is escaped for the Exec quoting, and that backslash once more for
        // the file's string escapes.
        assert_eq!(exec_arg("/a$b"), r#""/a\\$b""#);
    }
}
