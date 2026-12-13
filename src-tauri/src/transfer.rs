//! Import and export:
//! - Vistivka's own transfer file (.vistivka): accounts, settings and, sealed
//!   with a password of the user's choice, their passwords and tokens;
//! - accounts from Thunderbird (and Betterbird), read from its profile;
//! - mail: folders to .mbox files, and .mbox / .eml files into a folder of a
//!   mailbox (uploaded to the server, so every device sees them).

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::io::AsyncWriteExt;

use crate::imap::{self, Conn};
use crate::models::{Account, Scope, Security, ServerConfig, Settings};
use crate::{imap_op, mbox, relay, sync, utf7, vault, AppState};

type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// Errors the page shows in the user's language.
const WRONG_PASSWORD: &str = "wrong-password";
const NOT_OURS: &str = "not-a-vistivka-file";
const BUSY: &str = "transfer-busy";

const COLORS: [&str; 10] = [
    "#3b82f6", "#f97316", "#22c55e", "#a855f7", "#ef4444", "#14b8a6", "#eab308", "#ec4899",
    "#64748b", "#0ea5e9",
];

fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim().trim_end_matches('.').trim().to_string();
    if s.is_empty() {
        "_".into()
    } else {
        s
    }
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Debug builds only: a path from the end-to-end tests in place of a file
/// dialog, which no test can click through. Release builds always ask.
fn test_path(p: Option<String>) -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        p.filter(|s| !s.is_empty()).map(PathBuf::from)
    } else {
        None
    }
}

async fn pick_folder(app: &AppHandle) -> Option<PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |p| {
        let _ = tx.send(p);
    });
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

// ---- the transfer file ----------------------------------------------------------

const FORMAT: &str = "vistivka";
const EXT: &str = "vistivka";
/// In the sealed map, next to account ids, "channel:…" and "ai:…".
const GOOGLE_SECRET: &str = "settings:googleClientSecret";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferFile {
    format: String,
    version: u32,
    exported: String,
    accounts: Vec<Account>,
    #[serde(default)]
    settings: Option<Settings>,
    /// Passwords and tokens, sealed with the password given at export.
    #[serde(default)]
    secrets: Option<vault::Sealed>,
}

/// Save accounts (and settings) to a file. With a password their passwords,
/// sign-in tokens and the notification and AI tokens go too, sealed with it.
#[tauri::command]
pub async fn transfer_export(
    app: AppHandle,
    settings: bool,
    password: Option<String>,
    path: Option<String>,
) -> CmdResult<Option<String>> {
    let given = test_path(path);
    let st = app.state::<AppState>();
    let password = password.filter(|p| !p.is_empty());
    if password.is_some() && st.store.master_state() == "locked" {
        return Err(crate::store::LOCKED.into());
    }
    let accounts = st.store.accounts();
    let mut s = st.store.settings();
    let google_secret = std::mem::take(&mut s.google_client_secret);
    let mut map = HashMap::new();
    if password.is_some() {
        for a in &accounts {
            if let Ok(v) = st.store.password(&a.id) {
                map.insert(a.id.clone(), v);
            }
        }
        if settings {
            for key in s
                .channels
                .iter()
                .map(|c| relay::channel_key(&c.id))
                .chain(s.ai.iter().map(|a| relay::ai_key(&a.id)))
            {
                if let Ok(v) = st.store.secret(&key) {
                    map.insert(key, v);
                }
            }
            if !google_secret.is_empty() {
                map.insert(GOOGLE_SECRET.into(), google_secret);
            }
        }
    }

    let path = match given {
        Some(p) => p,
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let mut dialog = app
                .dialog()
                .file()
                .set_file_name(format!("Vistivka {}.{EXT}", today()))
                .add_filter("Vistivka", &[EXT]);
            if let Ok(dir) = app.path().document_dir() {
                dialog = dialog.set_directory(dir);
            }
            dialog.save_file(move |p| {
                let _ = tx.send(p);
            });
            let Some(path) = rx.await.ok().flatten().and_then(|p| p.into_path().ok()) else {
                return Ok(None);
            };
            path
        }
    };

    let secrets = match password {
        Some(pw) => Some(
            tokio::task::spawn_blocking(move || -> Result<vault::Sealed> {
                let kdf = vault::new_kdf()?;
                let key = vault::derive(&pw, &kdf)?;
                vault::seal(&key, &kdf, &map)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(err)?,
        ),
        None => None,
    };
    let file = TransferFile {
        format: FORMAT.into(),
        version: 1,
        exported: chrono::Utc::now().to_rfc3339(),
        accounts,
        settings: settings.then_some(s),
        secrets,
    };
    let json = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    tokio::fs::write(&path, json)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAccount {
    id: String,
    email: String,
    name: String,
    color: String,
    /// A mailbox with this address is already here: it is left as it is.
    exists: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreview {
    path: String,
    exported: String,
    accounts: Vec<FileAccount>,
    settings: bool,
    secrets: bool,
}

fn read_file(path: &Path) -> Result<TransferFile> {
    let data = std::fs::read(path)?;
    let file: TransferFile = serde_json::from_slice(&data).map_err(|_| anyhow!(NOT_OURS))?;
    if file.format != FORMAT {
        bail!(NOT_OURS);
    }
    Ok(file)
}

fn existing_emails(st: &AppState) -> HashMap<String, String> {
    st.store
        .accounts()
        .into_iter()
        .map(|a| (a.email.trim().to_lowercase(), a.id))
        .collect()
}

/// Pick a transfer file and say what is in it.
#[tauri::command]
pub async fn transfer_open(
    app: AppHandle,
    path: Option<String>,
) -> CmdResult<Option<TransferPreview>> {
    let path = match test_path(path) {
        Some(p) => p,
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .add_filter("Vistivka", &[EXT])
                .pick_file(move |p| {
                    let _ = tx.send(p);
                });
            let Some(path) = rx.await.ok().flatten().and_then(|p| p.into_path().ok()) else {
                return Ok(None);
            };
            path
        }
    };
    let file = read_file(&path).map_err(err)?;
    let have = existing_emails(&app.state::<AppState>());
    Ok(Some(TransferPreview {
        path: path.to_string_lossy().into_owned(),
        exported: file.exported,
        accounts: file
            .accounts
            .iter()
            .map(|a| FileAccount {
                id: a.id.clone(),
                email: a.email.clone(),
                name: a.name.clone(),
                color: a.color.clone(),
                exists: have.contains_key(&a.email.trim().to_lowercase()),
            })
            .collect(),
        settings: file.settings.is_some(),
        secrets: file.secrets.is_some(),
    }))
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    added: Vec<String>,
    /// Addresses already here.
    skipped: Vec<String>,
    /// Added without a password: the user has to type it (or sign in).
    need_password: Vec<String>,
    settings: bool,
}

/// Scope keys are account ids: follow the accounts to their ids here.
fn remap(scope: &Scope, ids: &HashMap<String, String>) -> Scope {
    scope
        .iter()
        .filter_map(|(k, v)| ids.get(k).map(|n| (n.clone(), v.clone())))
        .collect()
}

/// After accounts arrived: show them, start push mail, sync those that can sign in.
fn accounts_arrived(app: &AppHandle, ready: Vec<Account>) {
    sync::emit_changed(app, None, true, true);
    crate::idle::reconcile(app);
    for acc in ready {
        let a = app.clone();
        tauri::async_runtime::spawn(async move { sync::sync_account(&a, &acc).await });
    }
}

#[tauri::command]
pub async fn transfer_import(
    app: AppHandle,
    path: String,
    accounts: Vec<String>,
    settings: bool,
    password: Option<String>,
) -> CmdResult<ImportResult> {
    let file = read_file(Path::new(&path)).map_err(err)?;
    let secrets: HashMap<String, String> = match (&file.secrets, password.filter(|p| !p.is_empty()))
    {
        (Some(sealed), Some(pw)) => {
            let kdf = sealed.kdf.clone();
            let key = tokio::task::spawn_blocking(move || vault::derive(&pw, &kdf))
                .await
                .map_err(|e| e.to_string())?
                .map_err(err)?;
            vault::open(&key, sealed).ok_or(WRONG_PASSWORD)?
        }
        _ => HashMap::new(),
    };
    let st = app.state::<AppState>();
    let have = existing_emails(&st);
    let taken: HashSet<String> = st.store.accounts().into_iter().map(|a| a.id).collect();
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut out = ImportResult::default();
    let mut new = Vec::new();
    let mut seen = HashSet::new();
    for a in file.accounts.iter().filter(|a| accounts.contains(&a.id)) {
        let email = a.email.trim().to_lowercase();
        if let Some(id) = have.get(&email) {
            ids.insert(a.id.clone(), id.clone());
            out.skipped.push(a.email.clone());
            continue;
        }
        if !seen.insert(email) {
            continue;
        }
        let id = if taken.contains(&a.id) {
            uuid::Uuid::new_v4().simple().to_string()
        } else {
            a.id.clone()
        };
        ids.insert(a.id.clone(), id.clone());
        new.push((a.id.clone(), Account { id, ..a.clone() }));
    }
    st.store
        .add_accounts(new.iter().map(|(_, a)| a.clone()).collect())
        .map_err(err)?;
    let mut ready = Vec::new();
    for (old, acc) in &new {
        out.added.push(acc.id.clone());
        match secrets.get(old) {
            Some(v) if st.store.set_secret(&acc.id, v).is_ok() => ready.push(acc.clone()),
            _ => out.need_password.push(acc.id.clone()),
        }
    }

    if settings {
        if let Some(mut s) = file.settings {
            let current = st.store.settings();
            // Accounts already here keep their place in the scopes.
            for a in st.store.accounts() {
                ids.entry(a.id.clone()).or_insert(a.id);
            }
            s.desktop_scope = s.desktop_scope.as_ref().map(|sc| remap(sc, &ids));
            for c in &mut s.channels {
                c.scope = remap(&c.scope, &ids);
            }
            s.ai_scope = remap(&s.ai_scope, &ids);
            for r in &mut s.ai_rules {
                r.scope = remap(&r.scope, &ids);
            }
            for d in &mut s.digests {
                d.scope = remap(&d.scope, &ids);
            }
            s.mcp.folders = s.mcp.folders.as_ref().map(|sc| remap(sc, &ids));
            s.mcp.accounts = s
                .mcp
                .accounts
                .map(|l| l.iter().filter_map(|id| ids.get(id).cloned()).collect());
            // This computer's own.
            s.hardware_acceleration = current.hardware_acceleration;
            s.google_client_secret = match secrets.get(GOOGLE_SECRET) {
                Some(v) => v.clone(),
                None if s.google_client_id == current.google_client_id => {
                    current.google_client_secret.clone()
                }
                None => String::new(),
            };
            let keys: Vec<String> = s
                .channels
                .iter()
                .map(|c| relay::channel_key(&c.id))
                .chain(s.ai.iter().map(|a| relay::ai_key(&a.id)))
                .collect();
            crate::commands::settings_set(app.clone(), app.state::<AppState>(), s)?;
            for k in keys {
                if let Some(v) = secrets.get(&k) {
                    let _ = st.store.set_secret(&k, v);
                }
            }
            out.settings = true;
        }
    }
    accounts_arrived(&app, ready);
    Ok(out)
}

// ---- Thunderbird ----------------------------------------------------------------

/// An account found in another mail program.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ForeignAccount {
    /// Unique in one scan.
    pub key: String,
    pub source: String,
    pub profile: String,
    pub email: String,
    pub name: String,
    pub display_name: String,
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
    pub oauth: Option<String>,
    pub signature: String,
    #[serde(default)]
    pub exists: bool,
    /// Why it cannot come over ("pop3").
    #[serde(default)]
    pub problem: Option<String>,
}

/// prefs.js: `user_pref("name", value);` lines; string values unescaped.
fn parse_prefs(text: &str) -> HashMap<String, String> {
    fn string_at(s: &str) -> Option<(String, &str)> {
        let s = s.trim_start().strip_prefix('"')?;
        let mut end = None;
        let mut esc = false;
        for (i, c) in s.char_indices() {
            match c {
                _ if esc => esc = false,
                '\\' => esc = true,
                '"' => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let end = end?;
        let lit = &s[..end];
        let value = serde_json::from_str::<String>(&format!("\"{lit}\""))
            .unwrap_or_else(|_| lit.replace("\\\"", "\"").replace("\\\\", "\\"));
        Some((value, &s[end + 1..]))
    }
    let mut out = HashMap::new();
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("user_pref(") else {
            continue;
        };
        let Some((name, rest)) = string_at(rest) else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix(',') else {
            continue;
        };
        let value = match string_at(rest) {
            Some((v, _)) => v,
            None => rest
                .trim()
                .trim_end_matches(';')
                .trim()
                .trim_end_matches(')')
                .trim()
                .to_string(),
        };
        out.insert(name, value);
    }
    out
}

/// A plain-text signature from Thunderbird's HTML one.
fn html_to_text(html: &str) -> String {
    let mut s = html.replace("\r\n", "\n");
    for tag in [
        "<br>", "<br/>", "<br />", "</p>", "</div>", "<BR>", "</P>", "</DIV>",
    ] {
        s = s.replace(tag, &format!("{tag}\n"));
    }
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Accounts in one profile's prefs.js.
fn accounts_from_prefs(
    p: &HashMap<String, String>,
    source: &str,
    profile: &str,
) -> Vec<ForeignAccount> {
    let get = |k: String| {
        p.get(&k)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let num = |k: String| get(k).and_then(|v| v.parse::<i64>().ok());
    let mut out = Vec::new();
    let list = get("mail.accountmanager.accounts".into()).unwrap_or_default();
    for acc in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let Some(server) = get(format!("mail.account.{acc}.server")) else {
            continue;
        };
        let kind = get(format!("mail.server.{server}.type")).unwrap_or_default();
        if kind != "imap" && kind != "pop3" {
            continue; // Local Folders, news, feeds, chat
        }
        let Some(identity) = get(format!("mail.account.{acc}.identities")).and_then(|ids| {
            ids.split(',')
                .map(str::trim)
                .find(|s| !s.is_empty())
                .map(str::to_string)
        }) else {
            continue;
        };
        let Some(email) = get(format!("mail.identity.{identity}.useremail")) else {
            continue;
        };
        let srv = |f: &str| {
            get(format!("mail.server.{server}.real{f}"))
                .or_else(|| get(format!("mail.server.{server}.{f}")))
        };
        let host = srv("hostname").unwrap_or_default();
        let user = srv("userName")
            .or_else(|| srv("username"))
            .unwrap_or_else(|| email.clone());
        let port = num(format!("mail.server.{server}.port"));
        let security = match num(format!("mail.server.{server}.socketType")) {
            Some(3) => Security::Ssl,
            Some(1 | 2) => Security::Starttls,
            Some(0) => Security::None,
            _ if port == Some(993) || port.is_none() => Security::Ssl,
            _ => Security::Starttls,
        };
        let imap = ServerConfig {
            port: port.map_or(
                if matches!(security, Security::Ssl) {
                    993
                } else {
                    143
                },
                |p| p as u16,
            ),
            host: host.clone(),
            security,
            username: user.clone(),
        };

        // Outgoing: the identity's server, else the default one.
        let smtp_key = get(format!("mail.identity.{identity}.smtpServer"))
            .or_else(|| get("mail.smtp.defaultserver".into()))
            .or_else(|| get("mail.outgoingserver.defaultserver".into()));
        let smtp = smtp_key.and_then(|k| {
            ["mail.smtpserver", "mail.outgoingserver"]
                .iter()
                .find_map(|prefix| {
                    let host = get(format!("{prefix}.{k}.hostname"))?;
                    let port = num(format!("{prefix}.{k}.port")).filter(|p| *p > 0);
                    let security = match num(format!("{prefix}.{k}.try_ssl")) {
                        Some(3) => Security::Ssl,
                        Some(1 | 2) => Security::Starttls,
                        Some(0) => Security::None,
                        _ if port == Some(465) => Security::Ssl,
                        _ => Security::Starttls,
                    };
                    let port = port.map_or(
                        match security {
                            Security::Ssl => 465,
                            Security::Starttls => 587,
                            Security::None => 25,
                        },
                        |p| p as u16,
                    );
                    let username =
                        get(format!("{prefix}.{k}.username")).unwrap_or_else(|| user.clone());
                    Some(ServerConfig {
                        host,
                        port,
                        security,
                        username,
                    })
                })
        });
        let smtp = smtp.unwrap_or_else(|| ServerConfig {
            host: match host.strip_prefix("imap.") {
                Some(rest) => format!("smtp.{rest}"),
                None => host.clone(),
            },
            port: 465,
            security: Security::Ssl,
            username: user.clone(),
        });

        let h = host.to_lowercase();
        let oauth = (num(format!("mail.server.{server}.authMethod")) == Some(10)
            && (h.ends_with("gmail.com") || h.ends_with("googlemail.com")))
        .then(|| "google".to_string());
        let sig = get(format!("mail.identity.{identity}.htmlSigText")).unwrap_or_default();
        let signature =
            if get(format!("mail.identity.{identity}.htmlSigFormat")).as_deref() == Some("true") {
                html_to_text(&sig)
            } else {
                sig
            };
        out.push(ForeignAccount {
            key: format!("{profile}/{acc}"),
            source: source.into(),
            profile: profile.into(),
            name: srv("name").unwrap_or_else(|| email.clone()),
            display_name: get(format!("mail.identity.{identity}.fullName")).unwrap_or_default(),
            email,
            imap,
            smtp,
            oauth,
            signature,
            exists: false,
            problem: (kind == "pop3").then(|| "pop3".to_string()),
        });
    }
    out
}

/// Profiles listed in a Thunderbird folder's profiles.ini: (name, path).
fn profiles_in(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(ini) = std::fs::read_to_string(root.join("profiles.ini")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let (mut name, mut path, mut relative, mut in_profile) =
        (String::new(), String::new(), true, false);
    let mut flush = |name: &str, path: &str, relative: bool| {
        if !path.is_empty() {
            let p = if relative {
                root.join(path)
            } else {
                PathBuf::from(path)
            };
            let n = if name.is_empty() {
                path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
            } else {
                name.to_string()
            };
            out.push((n, p));
        }
    };
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            if in_profile {
                flush(&name, &path, relative);
            }
            in_profile = line.to_ascii_lowercase().starts_with("[profile");
            (name, path, relative) = (String::new(), String::new(), true);
        } else if in_profile {
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "Name" => name = v.trim().into(),
                    "Path" => path = v.trim().into(),
                    "IsRelative" => relative = v.trim() != "0",
                    _ => {}
                }
            }
        }
    }
    if in_profile {
        flush(&name, &path, relative);
    }
    out
}

/// Where Thunderbird and Betterbird keep their profiles on this system.
fn mozilla_roots() -> Vec<(&'static str, PathBuf)> {
    let mut v = Vec::new();
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            v.push(("Thunderbird", appdata.join("Thunderbird")));
            v.push(("Betterbird", appdata.join("Betterbird")));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(h) = &home {
            v.push(("Thunderbird", h.join("Library/Thunderbird")));
            v.push(("Betterbird", h.join("Library/Betterbird")));
        }
    } else if let Some(h) = &home {
        for (app, p) in [
            ("Thunderbird", ".thunderbird"),
            ("Thunderbird", ".config/thunderbird"),
            (
                "Thunderbird",
                ".var/app/org.mozilla.Thunderbird/.thunderbird",
            ),
            ("Thunderbird", "snap/thunderbird/common/.thunderbird"),
            ("Betterbird", ".betterbird"),
            (
                "Betterbird",
                ".var/app/eu.betterbird.Betterbird/.thunderbird",
            ),
        ] {
            v.push((app, h.join(p)));
        }
    }
    v
}

fn scan_profile(source: &str, name: &str, dir: &Path) -> Vec<ForeignAccount> {
    match std::fs::read_to_string(dir.join("prefs.js")) {
        Ok(text) => accounts_from_prefs(&parse_prefs(&text), source, name),
        Err(_) => Vec::new(),
    }
}

fn mark_existing(app: &AppHandle, mut list: Vec<ForeignAccount>) -> Vec<ForeignAccount> {
    let have = existing_emails(&app.state::<AppState>());
    for a in &mut list {
        a.exists = have.contains_key(&a.email.trim().to_lowercase());
    }
    list
}

/// Accounts of the Thunderbird and Betterbird profiles on this computer.
#[tauri::command]
pub fn foreign_scan(app: AppHandle) -> Vec<ForeignAccount> {
    let mut out = Vec::new();
    let mut done = HashSet::new();
    for (source, root) in mozilla_roots() {
        for (name, dir) in profiles_in(&root) {
            let key = std::fs::canonicalize(&dir).unwrap_or(dir.clone());
            if done.insert(key) {
                out.extend(scan_profile(source, &name, &dir));
            }
        }
    }
    mark_existing(&app, out)
}

/// A profile folder the user points at (a portable Thunderbird, a copy from
/// another computer): the profile itself or the folder with profiles.ini.
#[tauri::command]
pub async fn foreign_scan_folder(
    app: AppHandle,
    dir: Option<String>,
) -> CmdResult<Option<Vec<ForeignAccount>>> {
    let picked = match test_path(dir) {
        Some(d) => Some(d),
        None => pick_folder(&app).await,
    };
    let Some(dir) = picked else { return Ok(None) };
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut out = scan_profile("Thunderbird", &name, &dir);
    if out.is_empty() {
        for (n, d) in profiles_in(&dir) {
            out.extend(scan_profile("Thunderbird", &n, &d));
        }
    }
    Ok(Some(mark_existing(&app, out)))
}

/// Add accounts found in another program. Their passwords stay there
/// (Thunderbird encrypts them): the user types them, or signs in again.
#[tauri::command]
pub fn foreign_import(app: AppHandle, accounts: Vec<ForeignAccount>) -> CmdResult<ImportResult> {
    let st = app.state::<AppState>();
    let mut have: HashSet<String> = existing_emails(&st).into_keys().collect();
    let count = st.store.accounts().len();
    let mut out = ImportResult::default();
    let mut new = Vec::new();
    for f in accounts.into_iter().filter(|f| f.problem.is_none()) {
        if !have.insert(f.email.trim().to_lowercase()) {
            out.skipped.push(f.email);
            continue;
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        out.added.push(id.clone());
        out.need_password.push(id.clone());
        new.push(Account {
            id,
            email: f.email.trim().to_string(),
            name: if f.name.trim().is_empty() {
                f.email.trim().to_string()
            } else {
                f.name.trim().to_string()
            },
            display_name: f.display_name,
            color: COLORS[(count + new.len()) % COLORS.len()].into(),
            imap: f.imap,
            smtp: f.smtp,
            signature: f.signature,
            save_sent: true,
            enabled: true,
            is_default: false,
            oauth: f.oauth,
            trusted_senders: Vec::new(),
        });
    }
    st.store.add_accounts(new).map_err(err)?;
    accounts_arrived(&app, Vec::new());
    Ok(out)
}

// ---- mail: progress ---------------------------------------------------------------

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub job: String,
    /// "export" | "import"
    pub kind: &'static str,
    /// "running" | "done" | "cancelled" | "error"
    pub state: &'static str,
    pub account_id: String,
    /// The folder (export) or file (import) being worked on.
    pub current: String,
    pub done: u32,
    /// Import: already in the folder, or deleted in the file.
    pub skipped: u32,
    pub failed: u32,
    /// Export: messages in the chosen folders (known after the first pass).
    pub total: u32,
    pub bytes: u64,
    pub total_bytes: u64,
    pub error: Option<String>,
    /// Export: the folder the files went to.
    pub path: Option<String>,
    /// Import: the mailbox folder the mail went to.
    pub folder: Option<String>,
}

struct Job {
    progress: Progress,
    cancel: Arc<AtomicBool>,
}

/// One transfer at a time: they share the user's attention and the server.
static JOB: Mutex<Option<Job>> = Mutex::new(None);

fn start_job(kind: &'static str, account_id: &str) -> CmdResult<(Progress, Arc<AtomicBool>)> {
    let mut job = JOB.lock().unwrap();
    if job.as_ref().is_some_and(|j| j.progress.state == "running") {
        return Err(BUSY.into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let progress = Progress {
        job: uuid::Uuid::new_v4().simple().to_string(),
        kind,
        state: "running",
        account_id: account_id.into(),
        ..Default::default()
    };
    *job = Some(Job {
        progress: progress.clone(),
        cancel: cancel.clone(),
    });
    Ok((progress, cancel))
}

struct Reporter {
    app: AppHandle,
    last: Instant,
}

impl Reporter {
    fn new(app: &AppHandle) -> Self {
        Self {
            app: app.clone(),
            last: Instant::now() - Duration::from_secs(1),
        }
    }

    /// Tell the page, at most a few times a second unless `now`.
    fn report(&mut self, p: &Progress, now: bool) {
        if let Some(j) = JOB
            .lock()
            .unwrap()
            .as_mut()
            .filter(|j| j.progress.job == p.job)
        {
            j.progress = p.clone();
        }
        if now || self.last.elapsed() >= Duration::from_millis(250) {
            self.last = Instant::now();
            let _ = self.app.emit("mail-transfer", p);
        }
    }
}

#[tauri::command]
pub fn transfer_status() -> Option<Progress> {
    JOB.lock().unwrap().as_ref().map(|j| j.progress.clone())
}

/// Open the folder the last export wrote to.
#[tauri::command]
pub fn transfer_reveal(app: AppHandle) -> CmdResult<()> {
    let path = JOB
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|j| j.progress.path.clone())
        .ok_or("nothing exported")?;
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn transfer_cancel() {
    if let Some(j) = JOB.lock().unwrap().as_ref() {
        j.cancel.store(true, Ordering::SeqCst);
    }
}

// ---- mail: export ---------------------------------------------------------------------

/// "Work/Projects" → "Work - Projects.mbox" (names decoded from IMAP's UTF-7).
fn mbox_file_name(path: &str) -> String {
    let name = utf7::decode(path).replace(['/', '\\'], " - ");
    format!("{}.mbox", safe_name(&name))
}

fn unique_dir(base: PathBuf) -> PathBuf {
    if !base.exists() {
        return base;
    }
    let name = base
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    (2..)
        .map(|i| base.with_file_name(format!("{name} ({i})")))
        .find(|p| !p.exists())
        .expect("a free name")
}

/// Batches of at most 50 messages or 16 MB (a large one goes alone).
fn batches(sizes: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = Vec::new();
    let (mut cur, mut bytes) = (Vec::new(), 0u64);
    for &(uid, size) in sizes {
        if !cur.is_empty() && (cur.len() >= 50 || bytes + size as u64 > 16 << 20) {
            out.push(std::mem::take(&mut cur));
            bytes = 0;
        }
        cur.push(uid);
        bytes += size as u64;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Save folders of a mailbox as .mbox files in a folder the user picks
/// ("<address> <date>" inside it). Returns the job, or None if cancelled.
#[tauri::command]
pub async fn mail_export(
    app: AppHandle,
    account_id: String,
    folders: Vec<String>,
    dir: Option<String>,
) -> CmdResult<Option<String>> {
    let st = app.state::<AppState>();
    let acc = st.store.account(&account_id).map_err(err)?;
    let auth = st.auth(&acc).map_err(err)?;
    if folders.is_empty() {
        return Ok(None);
    }
    let picked = match test_path(dir) {
        Some(d) => Some(d),
        None => pick_folder(&app).await,
    };
    let Some(base) = picked else { return Ok(None) };
    let dest = unique_dir(base.join(safe_name(&format!("{} {}", acc.email, today()))));
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let (mut p, cancel) = start_job("export", &account_id)?;
    p.path = Some(dest.to_string_lossy().into_owned());
    let job = p.job.clone();
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut rep = Reporter::new(&app2);
        rep.report(&p, true);
        let mut conn = Conn::standalone(&acc.imap, auth);
        match export(&mut conn, &folders, &dest, &cancel, &mut p, &mut rep).await {
            Ok(()) => {
                p.state = if cancel.load(Ordering::SeqCst) {
                    "cancelled"
                } else {
                    "done"
                }
            }
            Err(e) => {
                p.state = "error";
                p.error = Some(format!("{e:#}"));
            }
        }
        rep.report(&p, true);
    });
    Ok(Some(job))
}

async fn export(
    conn: &mut Conn,
    folders: &[String],
    dest: &Path,
    cancel: &AtomicBool,
    p: &mut Progress,
    rep: &mut Reporter,
) -> Result<()> {
    // First how much there is, so the bar means something.
    let mut plan = Vec::new();
    for f in folders {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        p.current = utf7::decode(f);
        rep.report(p, false);
        let sizes = imap_op!(conn, conn.fetch_sizes(f)).with_context(|| utf7::decode(f))?;
        p.total += sizes.len() as u32;
        p.total_bytes += sizes.iter().map(|(_, s)| *s as u64).sum::<u64>();
        plan.push((f, sizes));
    }
    let mut names = HashSet::new();
    for (f, sizes) in plan {
        p.current = utf7::decode(f);
        let mut name = mbox_file_name(f);
        let mut i = 2;
        while !names.insert(name.to_lowercase()) {
            name = format!("{} ({i}).mbox", name.trim_end_matches(".mbox"));
            i += 1;
        }
        let mut out = tokio::fs::File::create(dest.join(&name))
            .await
            .with_context(|| name.clone())?;
        for batch in batches(&sizes) {
            if cancel.load(Ordering::SeqCst) {
                out.flush().await?;
                return Ok(());
            }
            let set = imap::uid_set(&batch);
            let fetched = match imap_op!(conn, conn.fetch_bodies(f, &set)) {
                Ok(v) => v,
                // A dropped connection: once more on a fresh one.
                Err(_) => match imap_op!(conn, conn.fetch_bodies(f, &set)) {
                    Ok(v) => v,
                    Err(e) => {
                        p.failed += batch.len() as u32;
                        p.error = Some(format!("{e:#}"));
                        rep.report(p, false);
                        continue;
                    }
                },
            };
            let mut buf = Vec::new();
            let batch_bytes: u64 = sizes
                .iter()
                .filter(|(u, _)| batch.contains(u))
                .map(|(_, s)| *s as u64)
                .sum();
            // Gone from the server since the count.
            p.skipped += batch.len().saturating_sub(fetched.len()) as u32;
            for m in fetched {
                let state = mbox::State {
                    seen: m.seen,
                    flagged: m.flagged,
                    answered: m.answered,
                    deleted: false,
                };
                mbox::write_message(
                    &mut buf,
                    &m.body,
                    state,
                    m.internal_date.or_else(|| mbox::date(&m.body)),
                );
                p.done += 1;
            }
            p.bytes += batch_bytes;
            out.write_all(&buf).await.with_context(|| name.clone())?;
            rep.report(p, false);
        }
        out.flush().await?;
    }
    Ok(())
}

// ---- mail: import -----------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFile {
    path: String,
    name: String,
    size: u64,
    /// "mbox" | "eml"
    kind: &'static str,
}

/// What a file holds: many messages, one, or neither.
fn file_kind(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if matches!(
        ext.as_str(),
        "msf" | "dat" | "sqlite" | "json" | "ini" | "js" | "exe" | "dll" | "lnk"
    ) {
        return None;
    }
    let mut start = [0u8; 512];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut start))
        .ok()?;
    let start = &start[..n];
    if mbox::looks_like_mbox(start) {
        return Some("mbox");
    }
    let header_like = start.split(|&b| b == b'\n').next().is_some_and(|l| {
        let name = l.split(|&b| b == b':').next().unwrap_or(&[]);
        l.contains(&b':')
            && !name.is_empty()
            && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    });
    (ext == "eml" || header_like).then_some("eml")
}

fn import_file(path: PathBuf) -> Option<ImportFile> {
    let kind = file_kind(&path)?;
    let size = std::fs::metadata(&path).ok()?.len();
    Some(ImportFile {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: path.to_string_lossy().into_owned(),
        size,
        kind,
    })
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<ImportFile>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if out.len() >= 20_000 {
            return;
        }
        if p.is_dir() {
            if depth < 6 {
                walk(&p, depth + 1, out);
            }
        } else if let Some(f) = import_file(p) {
            out.push(f);
        }
    }
}

/// Files to import: picked one by one, or every message file in a folder
/// (as eM Client and others export: a folder of .eml files).
#[tauri::command]
pub async fn mail_import_pick(
    app: AppHandle,
    folder: bool,
    path: Option<String>,
) -> CmdResult<Vec<ImportFile>> {
    if let Some(p) = test_path(path.clone()).filter(|_| !folder) {
        return Ok(import_file(p).into_iter().collect());
    }
    if folder {
        let picked = match test_path(path) {
            Some(d) => Some(d),
            None => pick_folder(&app).await,
        };
        let Some(dir) = picked else {
            return Ok(Vec::new());
        };
        return tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            walk(&dir, 0, &mut out);
            out
        })
        .await
        .map_err(|e| e.to_string());
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("mbox, eml", &["mbox", "mbx", "eml"])
        .add_filter("*", &["*"])
        .pick_files(move |files| {
            let _ = tx.send(files);
        });
    let files = rx.await.ok().flatten().unwrap_or_default();
    Ok(files
        .into_iter()
        .filter_map(|f| f.into_path().ok())
        .filter_map(import_file)
        .collect())
}

/// Upload messages from files into a folder of a mailbox. Messages already
/// there (same Message-ID) and ones deleted in the file are skipped; read,
/// flagged and answered marks and the date come along.
#[tauri::command]
pub async fn mail_import(
    app: AppHandle,
    account_id: String,
    folder: String,
    files: Vec<String>,
) -> CmdResult<String> {
    let st = app.state::<AppState>();
    let acc = st.store.account(&account_id).map_err(err)?;
    let auth = st.auth(&acc).map_err(err)?;
    let (mut p, cancel) = start_job("import", &account_id)?;
    p.folder = Some(folder.clone());
    p.total_bytes = files
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok())
        .map(|m| m.len())
        .sum();
    let job = p.job.clone();
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut rep = Reporter::new(&app2);
        rep.report(&p, true);
        let mut up = Uploader {
            conn: Conn::standalone(&acc.imap, auth),
            folder,
            known: HashSet::new(),
            fails: 0,
        };
        match import(&mut up, &files, &cancel, &mut p, &mut rep).await {
            Ok(()) => {
                p.state = if cancel.load(Ordering::SeqCst) {
                    "cancelled"
                } else {
                    "done"
                }
            }
            Err(e) => {
                p.state = "error";
                p.error = Some(format!("{e:#}"));
            }
        }
        rep.report(&p, true);
        if p.done > 0 {
            let _ = sync::sync_one_folder(&app2, &acc, &up.folder).await;
        }
    });
    Ok(job)
}

struct Uploader {
    conn: Conn,
    folder: String,
    known: HashSet<String>,
    /// Failures in a row: past a few the server is not taking the mail.
    fails: u32,
}

impl Uploader {
    async fn put(&mut self, raw: &[u8], p: &mut Progress) -> Result<()> {
        let state = mbox::state_of(raw);
        let id = mbox::message_id(raw);
        if state.deleted || id.as_ref().is_some_and(|i| self.known.contains(i)) {
            p.skipped += 1;
            return Ok(());
        }
        let mut flags = Vec::new();
        if state.seen {
            flags.push("\\Seen");
        }
        if state.flagged {
            flags.push("\\Flagged");
        }
        if state.answered {
            flags.push("\\Answered");
        }
        let flags = format!("({})", flags.join(" "));
        let date = mbox::date(raw).map(mbox::imap_date);
        let body = mbox::for_upload(raw);
        let conn = &mut self.conn;
        let mut r = imap_op!(
            conn,
            conn.append_at(&self.folder, &flags, date.as_deref(), &body)
        );
        if r.is_err() {
            // A dropped connection, or a date the server does not take.
            r = imap_op!(conn, conn.append_at(&self.folder, &flags, None, &body));
        }
        match r {
            Ok(()) => {
                p.done += 1;
                self.fails = 0;
                if let Some(i) = id {
                    self.known.insert(i);
                }
                Ok(())
            }
            Err(e) => {
                p.failed += 1;
                self.fails += 1;
                p.error = Some(format!("{e:#}"));
                if self.fails >= 5 {
                    return Err(e);
                }
                Ok(())
            }
        }
    }
}

async fn import(
    up: &mut Uploader,
    files: &[String],
    cancel: &AtomicBool,
    p: &mut Progress,
    rep: &mut Reporter,
) -> Result<()> {
    let folder = up.folder.clone();
    let conn = &mut up.conn;
    up.known = imap_op!(conn, conn.message_ids(&folder)).with_context(|| utf7::decode(&folder))?;
    for file in files {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let path = Path::new(file);
        p.current = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        rep.report(p, false);
        let base = p.bytes;
        match file_kind(path) {
            Some("mbox") => {
                let f = std::fs::File::open(path).with_context(|| p.current.clone())?;
                let mut r = mbox::Reader::new(BufReader::with_capacity(1 << 20, f));
                loop {
                    if cancel.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    let Some(m) = r.next_message().with_context(|| p.current.clone())? else {
                        break;
                    };
                    p.bytes = base + r.read;
                    up.put(&m, p).await?;
                    rep.report(p, false);
                }
            }
            Some(_) => {
                let raw = tokio::fs::read(path)
                    .await
                    .with_context(|| p.current.clone())?;
                up.put(&raw, p).await?;
            }
            None => p.failed += 1,
        }
        p.bytes = base + std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        rep.report(p, false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFS: &str = r#"
// Mozilla User Preferences
user_pref("mail.accountmanager.accounts", "account1,account2,account3");
user_pref("mail.account.account1.identities", "id1");
user_pref("mail.account.account1.server", "server1");
user_pref("mail.account.account2.server", "server2");
user_pref("mail.account.account3.identities", "id3");
user_pref("mail.account.account3.server", "server3");
user_pref("mail.identity.id1.fullName", "Олена \"Демо\"");
user_pref("mail.identity.id1.useremail", "olena@example.com");
user_pref("mail.identity.id1.smtpServer", "smtp1");
user_pref("mail.identity.id1.htmlSigFormat", true);
user_pref("mail.identity.id1.htmlSigText", "<b>Олена</b><br>тел. 123");
user_pref("mail.identity.id3.useremail", "old@pop.example");
user_pref("mail.server.server1.authMethod", 10);
user_pref("mail.server.server1.hostname", "imap.gmail.com");
user_pref("mail.server.server1.name", "Gmail");
user_pref("mail.server.server1.port", 993);
user_pref("mail.server.server1.socketType", 3);
user_pref("mail.server.server1.type", "imap");
user_pref("mail.server.server1.userName", "olena@example.com");
user_pref("mail.server.server2.hostname", "Local Folders");
user_pref("mail.server.server2.type", "none");
user_pref("mail.server.server3.hostname", "pop.example");
user_pref("mail.server.server3.type", "pop3");
user_pref("mail.smtp.defaultserver", "smtp1");
user_pref("mail.smtpserver.smtp1.hostname", "smtp.gmail.com");
user_pref("mail.smtpserver.smtp1.port", 465);
user_pref("mail.smtpserver.smtp1.try_ssl", 3);
user_pref("mail.smtpserver.smtp1.username", "olena@example.com");
"#;

    #[test]
    fn thunderbird_prefs() {
        let list = accounts_from_prefs(&parse_prefs(PREFS), "Thunderbird", "default");
        assert_eq!(list.len(), 2);
        let g = &list[0];
        assert_eq!(g.email, "olena@example.com");
        assert_eq!(g.display_name, "Олена \"Демо\"");
        assert_eq!(g.name, "Gmail");
        assert_eq!(
            (g.imap.host.as_str(), g.imap.port, g.imap.security),
            ("imap.gmail.com", 993, Security::Ssl)
        );
        assert_eq!(
            (g.smtp.host.as_str(), g.smtp.port, g.smtp.security),
            ("smtp.gmail.com", 465, Security::Ssl)
        );
        assert_eq!(g.oauth.as_deref(), Some("google"));
        assert_eq!(g.signature, "Олена\nтел. 123");
        assert_eq!(list[1].problem.as_deref(), Some("pop3"));
    }

    #[test]
    fn profiles_ini() {
        let dir =
            std::env::temp_dir().join(format!("vistivka-tb-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("profiles.ini"),
            "[Install1]\nDefault=Profiles/a.default\n\n[Profile0]\nName=default\nIsRelative=1\nPath=Profiles/a.default\n\n[Profile1]\nName=work\nIsRelative=0\nPath=D:\\TB\\work\n[General]\nVersion=2\n",
        )
        .unwrap();
        let p = profiles_in(&dir);
        assert_eq!(p.len(), 2);
        assert_eq!(
            p[0],
            ("default".to_string(), dir.join("Profiles/a.default"))
        );
        assert_eq!(p[1], ("work".to_string(), PathBuf::from("D:\\TB\\work")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_names_and_batches() {
        assert_eq!(mbox_file_name("Work/Projects"), "Work - Projects.mbox");
        assert_eq!(mbox_file_name("a:b?"), "a_b_.mbox");
        let sizes: Vec<(u32, u32)> = (1..=120)
            .map(|u| (u, 1000))
            .chain([(500, 40 << 20)])
            .collect();
        let b = batches(&sizes);
        assert_eq!(
            b.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![50, 50, 20, 1]
        );
    }
}
