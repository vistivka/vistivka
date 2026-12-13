//! One click to connect Claude Desktop or Cursor: their own settings file gets a
//! "vistivka" entry, and loses it again on "disconnect". The file is copied
//! aside once before Vistivka first changes it, and left alone if it is not
//! plain JSON (the user then adds the entry by hand).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use crate::AppState;

const ENTRY: &str = "vistivka";
/// Tests point this at a scratch folder instead of the user's own home.
const HOME_ENV: &str = "VISTIVKA_CLIENTS_HOME";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ClientConfig {
    pub key: String,
    pub name: String,
    /// The program's settings folder exists.
    pub installed: bool,
    /// Its settings name Vistivka.
    pub connected: bool,
    /// The settings file (the first one, if there are two).
    pub path: String,
}

fn home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os(HOME_ENV) {
        return Some(PathBuf::from(h));
    }
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Where each program keeps its MCP settings. Claude Desktop from the Microsoft
/// Store keeps them in its package folder.
fn files(key: &str) -> Vec<PathBuf> {
    let Some(home) = home() else { return vec![] };
    let test = std::env::var_os(HOME_ENV).is_some();
    match key {
        "desktop" => {
            if cfg!(windows) {
                let roaming = std::env::var_os("APPDATA")
                    .filter(|_| !test)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData").join("Roaming"));
                let local = std::env::var_os("LOCALAPPDATA")
                    .filter(|_| !test)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData").join("Local"));
                vec![
                    roaming.join("Claude").join("claude_desktop_config.json"),
                    local
                        .join("Packages")
                        .join("Claude_pzs8sxrjxfjjc")
                        .join("LocalCache")
                        .join("Roaming")
                        .join("Claude")
                        .join("claude_desktop_config.json"),
                ]
            } else if cfg!(target_os = "macos") {
                vec![home
                    .join("Library")
                    .join("Application Support")
                    .join("Claude")
                    .join("claude_desktop_config.json")]
            } else {
                vec![home
                    .join(".config")
                    .join("Claude")
                    .join("claude_desktop_config.json")]
            }
        }
        "cursor" => vec![home.join(".cursor").join("mcp.json")],
        _ => vec![],
    }
}

fn name(key: &str) -> &'static str {
    match key {
        "desktop" => "Claude Desktop",
        _ => "Cursor",
    }
}

/// The settings folders that exist: the program is there.
fn present(key: &str) -> Vec<PathBuf> {
    files(key)
        .into_iter()
        .filter(|f| f.parent().is_some_and(Path::is_dir))
        .collect()
}

fn read(path: &Path) -> Result<Map<String, Value>> {
    match std::fs::read_to_string(path) {
        Ok(s) if s.trim().is_empty() => Ok(Map::new()),
        Ok(s) => match serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')) {
            Ok(Value::Object(m)) => Ok(m),
            _ => bail!(
                "{} is not plain JSON: add Vistivka to it by hand",
                path.display()
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e.into()),
    }
}

fn has_entry(path: &Path) -> bool {
    read(path)
        .ok()
        .and_then(|m| m.get("mcpServers")?.get(ENTRY).cloned())
        .is_some()
}

fn entry(key: &str, port: u16, token: &str) -> Value {
    match key {
        "desktop" => json!({
            "command": std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
            "args": ["--mcp", "--port", port.to_string()],
            "env": { "VISTIVKA_MCP_TOKEN": token },
        }),
        _ => json!({
            "url": format!("http://127.0.0.1:{port}/mcp"),
            "headers": { "Authorization": format!("Bearer {token}") },
        }),
    }
}

/// Put the entry in (or take it out), keeping everything else as it was.
fn write(path: &Path, entry: Option<Value>) -> Result<()> {
    let mut m = read(path)?;
    if path.exists() {
        let backup = path.with_extension("json.vistivka-backup");
        if !backup.exists() {
            std::fs::copy(path, &backup)?;
        }
    }
    let servers = m
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(servers) = servers else {
        bail!("{}: mcpServers is not an object", path.display());
    };
    match entry {
        Some(e) => {
            servers.insert(ENTRY.into(), e);
        }
        None => {
            servers.remove(ENTRY);
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.vistivka-tmp");
    let mut text = serde_json::to_string_pretty(&Value::Object(m))?;
    text.push('\n');
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn list() -> Vec<ClientConfig> {
    ["desktop", "cursor"]
        .iter()
        .map(|k| {
            let here = present(k);
            ClientConfig {
                key: k.to_string(),
                name: name(k).into(),
                installed: !here.is_empty(),
                connected: here.iter().any(|p| has_entry(p)),
                path: here
                    .first()
                    .cloned()
                    .or_else(|| files(k).into_iter().next())
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
            }
        })
        .collect()
}

#[tauri::command]
pub fn mcp_clients() -> Vec<ClientConfig> {
    list()
}

/// Connect (or disconnect) a program; it picks the change up when restarted.
#[tauri::command]
pub fn mcp_client_connect(
    app: AppHandle,
    key: String,
    on: bool,
) -> Result<Vec<ClientConfig>, String> {
    connect(&app, &key, on).map_err(|e| format!("{e:#}"))?;
    Ok(list())
}

fn connect(app: &AppHandle, key: &str, on: bool) -> Result<()> {
    let here = present(key);
    if here.is_empty() {
        bail!("{} is not installed on this computer", name(key));
    }
    let entry = if on {
        let st = app.state::<AppState>();
        let port = st.store.settings().mcp.port;
        let token = crate::mcp::key(&st).ok_or_else(|| anyhow!("Vistivka is locked"))?;
        Some(self::entry(key, port, &token))
    } else {
        None
    };
    for p in here {
        write(&p, entry.clone())?;
    }
    Ok(())
}

/// The key or the port changed: programs connected here get the new one.
pub fn refresh(app: &AppHandle) {
    for k in ["desktop", "cursor"] {
        if present(k).iter().any(|p| has_entry(p)) {
            if let Err(e) = connect(app, k, true) {
                log::warn!("mcp clients: {e:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_goes_in_and_out_keeping_the_rest() {
        let dir = std::env::temp_dir().join(format!("vistivka-clients-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("claude_desktop_config.json");
        std::fs::write(
            &path,
            r#"{"zeta":1,"mcpServers":{"other":{"command":"x"}},"alpha":true}"#,
        )
        .unwrap();
        write(&path, Some(entry("desktop", 5000, "lst_k"))).unwrap();
        let m = read(&path).unwrap();
        // Order and other entries stay.
        assert_eq!(
            m.keys().collect::<Vec<_>>(),
            ["zeta", "mcpServers", "alpha"]
        );
        assert_eq!(m["mcpServers"]["other"]["command"], "x");
        assert_eq!(m["mcpServers"][ENTRY]["args"][2], "5000");
        assert_eq!(m["mcpServers"][ENTRY]["env"]["VISTIVKA_MCP_TOKEN"], "lst_k");
        assert!(has_entry(&path));
        // The first version was kept aside.
        let backup = std::fs::read_to_string(path.with_extension("json.vistivka-backup")).unwrap();
        assert!(!backup.contains(ENTRY));
        write(&path, None).unwrap();
        assert!(!has_entry(&path));
        assert_eq!(read(&path).unwrap()["mcpServers"]["other"]["command"], "x");
        // Not plain JSON: left alone.
        std::fs::write(&path, "{ // comment\n}").unwrap();
        assert!(write(&path, Some(entry("cursor", 1, "k"))).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ // comment\n}");
        // A new file.
        let fresh = dir.join("sub").join("mcp.json");
        write(&fresh, Some(entry("cursor", 7, "k"))).unwrap();
        assert_eq!(
            read(&fresh).unwrap()["mcpServers"][ENTRY]["url"],
            "http://127.0.0.1:7/mcp"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
