//! Accounts and settings persisted as JSON in the data folder's `config`
//! subfolder; the user may move the folder, sync it with another computer or
//! carry it to a new system. (Mail lives beside it in `mail`, see mailhome.rs.)
//!
//! Passwords (or OAuth refresh tokens) live either in the OS credential store
//! (Windows Credential Manager, macOS Keychain, Secret Service on Linux; a file
//! on this computer where there is none) or, once a master password is set,
//! sealed in the data folder (see vault.rs) so they travel with it.
//!
//! Another computer may change the files through a synced folder: `refresh`
//! notices that, and every change is made on the latest version from disk.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::SystemTime;

use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::models::{Account, AccountInput, Settings};
use crate::vault::{self, Kdf, Key, Sealed};

const ACCOUNTS: &str = "accounts.json";
const SETTINGS: &str = "settings.json";
const VAULT: &str = "vault.json";
/// The address book (written by `contacts`).
pub const CONTACTS: &str = "contacts.json";
pub const CALENDAR: &str = crate::calendar::FILE;
pub const PGP: &str = crate::pgpmail::FILE;
/// The data folder's subfolder with the files below.
const CONFIG: &str = "config";
/// The data folder's settings part.
const DATA_FILES: [&str; 6] = [ACCOUNTS, SETTINGS, VAULT, CONTACTS, CALENDAR, PGP];
/// Error text while passwords are sealed and the master password was not entered here.
pub const LOCKED: &str = "master password required";
/// Error text when the system keychain did not answer (a locked KDE wallet or GNOME keyring whose
/// prompt was refused): the secret may well be there, unlike "password not found".
pub const NO_ANSWER: &str = "the system keychain did not answer";
/// Credential store entry with the master key (not the password).
const KEY_ENTRY: &str = "vault-key";

enum Read<T> {
    Missing,
    /// There, but not readable now: half-synced, or a cloud placeholder.
    Bad,
    Ok(T),
}

fn read_file<T: DeserializeOwned>(path: &Path) -> Read<T> {
    match fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Read::Missing,
        Err(_) => Read::Bad,
        Ok(b) => serde_json::from_slice(&b).map_or(Read::Bad, Read::Ok),
    }
}

fn read_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    match read_file(path) {
        Read::Ok(v) => v,
        _ => T::default(),
    }
}

pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&tmp, path).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

#[cfg(unix)]
fn private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
fn private(_: &Path) {}

/// Modification time and size: a synced file arrives with the other computer's time.
pub(crate) type Stamp = Option<(SystemTime, u64)>;

pub(crate) fn stamp(path: &Path) -> Stamp {
    fs::metadata(path)
        .ok()
        .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))
}

fn normalize_senders(v: Vec<String>) -> Vec<String> {
    let mut v: Vec<String> = v
        .into_iter()
        .map(|a| a.trim().to_lowercase())
        .filter(|a| a.contains('@'))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The password ids ("<prefix>:<id>") of the server books or calendars in a
/// contacts or calendar file (those with an address).
fn dav_secret_ids(file: &Path, list: &str, prefix: &str) -> Vec<String> {
    let Some(v) = fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    else {
        return Vec::new();
    };
    v[list]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|x| x["url"].as_str().is_some_and(|u| !u.is_empty()))
                .filter_map(|x| x["id"].as_str().map(|id| format!("{prefix}:{id}")))
                .collect()
        })
        .unwrap_or_default()
}

pub fn same_dir(a: &Path, b: &Path) -> bool {
    let c = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    c(a) == c(b)
}

/// Accounts in a data folder's accounts.json, if it has one.
pub fn accounts_in(dir: &Path) -> Option<usize> {
    let file = dir.join(CONFIG).join(ACCOUNTS);
    match read_file::<Vec<serde_json::Value>>(&file) {
        Read::Ok(v) => Some(v.len()),
        Read::Bad => Some(0),
        Read::Missing => None,
    }
}

// ---- where the data folder is ---------------------------------------------

/// Kept on this computer only: which folder holds the data.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    data_dir: PathBuf,
}

fn location_path(local: &Path) -> PathBuf {
    local.join("location.json")
}

/// The data folder chosen on this computer, or the default one.
pub fn data_dir(local: &Path, default: &Path) -> PathBuf {
    match read_file::<Location>(&location_path(local)) {
        Read::Ok(l) if !l.data_dir.as_os_str().is_empty() => l.data_dir,
        _ => default.to_path_buf(),
    }
}

fn save_location(local: &Path, default: &Path, dir: &Path) -> Result<()> {
    let path = location_path(local);
    if same_dir(dir, default) {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    } else {
        write_json(
            &path,
            &Location {
                data_dir: dir.to_path_buf(),
            },
        )
    }
}

// ---- the store --------------------------------------------------------------

enum Secrets {
    /// No master password: each secret in the OS credential store.
    System,
    /// Sealed in the data folder; the master password was not entered on this computer.
    Locked,
    Open {
        key: Key,
        kdf: Kdf,
        map: HashMap<String, String>,
    },
}

/// What another computer changed, as `refresh` found it.
#[derive(Default)]
pub struct Changes {
    pub accounts: bool,
    /// Accounts added, removed or edited.
    pub account_ids: Vec<String>,
    pub settings: bool,
    pub secrets: bool,
}

impl Changes {
    pub fn any(&self) -> bool {
        self.accounts || self.settings || self.secrets
    }

    fn merge(&mut self, o: Changes) {
        self.accounts |= o.accounts;
        self.account_ids.extend(o.account_ids);
        self.settings |= o.settings;
        self.secrets |= o.secrets;
    }
}

fn changed_ids(old: &[Account], new: &[Account]) -> Vec<String> {
    let json = |a: &Account| serde_json::to_string(a).unwrap_or_default();
    let mut ids: Vec<String> = old
        .iter()
        .filter(|a| new.iter().find(|b| b.id == a.id).map(json) != Some(json(a)))
        .map(|a| a.id.clone())
        .collect();
    ids.extend(
        new.iter()
            .filter(|b| !old.iter().any(|a| a.id == b.id))
            .map(|b| b.id.clone()),
    );
    ids
}

pub struct Store {
    dir: RwLock<PathBuf>,
    default_dir: PathBuf,
    /// This computer only: fallback secrets, the remembered master key.
    local: PathBuf,
    /// Credential store service name: the app identifier.
    service: String,
    accounts: RwLock<Vec<Account>>,
    /// accounts.json was read (it may also simply not exist yet).
    accounts_ok: AtomicBool,
    /// accounts.json exists and was read: the list is the real one.
    accounts_known: AtomicBool,
    settings: RwLock<Settings>,
    secrets: RwLock<Secrets>,
    stamps: Mutex<HashMap<&'static str, Stamp>>,
    /// Found by `catch_up` before a change; reported by the next `refresh`.
    pending: Mutex<Changes>,
    /// The keychain's prompt was refused: checks in the background stop asking (the prompt would
    /// come back every few minutes) until mail is checked by hand.
    keychain_refused: AtomicBool,
    /// One keychain read at a time, so reads waiting behind a refused prompt learn the answer
    /// instead of putting up a prompt each.
    keychain_turn: Mutex<()>,
}

impl Store {
    pub fn load(dir: PathBuf, default_dir: PathBuf, local: PathBuf, service: String) -> Self {
        let _ = fs::create_dir_all(dir.join(CONFIG));
        let _ = fs::create_dir_all(&local);
        let s = Self {
            dir: RwLock::new(dir),
            default_dir,
            local,
            service,
            accounts: RwLock::new(Vec::new()),
            accounts_ok: AtomicBool::new(true),
            accounts_known: AtomicBool::new(false),
            settings: RwLock::new(Settings::default()),
            secrets: RwLock::new(Secrets::System),
            stamps: Mutex::new(HashMap::new()),
            pending: Mutex::new(Changes::default()),
            keychain_refused: AtomicBool::new(false),
            keychain_turn: Mutex::new(()),
        };
        s.load_accounts(true);
        s.load_settings(true);
        s.load_secrets(true);
        s
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.read().unwrap().join(CONFIG).join(name)
    }

    /// A file of the data folder's settings part (the address book, say).
    pub fn config_file(&self, name: &str) -> PathBuf {
        self.path(name)
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.read().unwrap().clone()
    }

    pub fn is_default_dir(&self) -> bool {
        same_dir(&self.dir(), &self.default_dir)
    }

    /// The account list is the real one, so local data of accounts not in it can go.
    pub fn accounts_known(&self) -> bool {
        self.accounts_known.load(Ordering::SeqCst)
    }

    fn record(&self, name: &'static str, st: Stamp) {
        self.stamps.lock().unwrap().insert(name, st);
    }

    fn changed(&self, name: &'static str) -> bool {
        self.stamps.lock().unwrap().get(name) != Some(&stamp(&self.path(name)))
    }

    /// Re-read accounts.json; true if the list was replaced. At startup a
    /// missing file means no accounts; later it is taken as a sync in progress.
    fn load_accounts(&self, startup: bool) -> bool {
        let path = self.path(ACCOUNTS);
        let st = stamp(&path);
        match read_file::<Vec<Account>>(&path) {
            Read::Ok(v) => {
                *self.accounts.write().unwrap() = v;
                self.accounts_ok.store(true, Ordering::SeqCst);
                self.accounts_known.store(true, Ordering::SeqCst);
            }
            Read::Missing if startup => {
                self.accounts.write().unwrap().clear();
                self.accounts_ok.store(true, Ordering::SeqCst);
                self.accounts_known.store(false, Ordering::SeqCst);
            }
            Read::Missing => {
                self.record(ACCOUNTS, st);
                return false;
            }
            Read::Bad => {
                // Not recorded: tried again on the next refresh.
                self.accounts_ok.store(false, Ordering::SeqCst);
                if startup {
                    self.accounts_known.store(false, Ordering::SeqCst);
                }
                return false;
            }
        }
        self.record(ACCOUNTS, st);
        true
    }

    fn load_settings(&self, startup: bool) -> bool {
        let path = self.path(SETTINGS);
        let st = stamp(&path);
        match read_file::<Settings>(&path) {
            Read::Ok(v) => *self.settings.write().unwrap() = v,
            Read::Missing if startup => *self.settings.write().unwrap() = Settings::default(),
            Read::Missing => {
                self.record(SETTINGS, st);
                return false;
            }
            Read::Bad => return false,
        }
        self.record(SETTINGS, st);
        true
    }

    fn load_secrets(&self, startup: bool) {
        let path = self.path(VAULT);
        let st = stamp(&path);
        let next = match read_file::<Sealed>(&path) {
            Read::Missing => Secrets::System,
            Read::Bad if startup => Secrets::Locked,
            Read::Bad => return,
            Read::Ok(sealed) => {
                let current = match &*self.secrets.read().unwrap() {
                    Secrets::Open { key, .. } => Some(*key),
                    _ => None,
                };
                let opened = current
                    .into_iter()
                    .chain(self.remembered_key())
                    .find_map(|k| vault::open(&k, &sealed).map(|map| (k, map)));
                match opened {
                    Some((key, map)) => Secrets::Open {
                        key,
                        kdf: sealed.kdf,
                        map,
                    },
                    None => Secrets::Locked,
                }
            }
        };
        *self.secrets.write().unwrap() = next;
        self.record(VAULT, st);
    }

    fn detect(&self) -> Changes {
        let mut ch = Changes::default();
        if self.changed(ACCOUNTS) || !self.accounts_ok.load(Ordering::SeqCst) {
            let old = self.accounts();
            if self.load_accounts(false) {
                let ids = changed_ids(&old, &self.accounts());
                ch.accounts = !ids.is_empty()
                    || old
                        .iter()
                        .map(|a| &a.id)
                        .ne(self.accounts().iter().map(|a| &a.id));
                ch.account_ids = ids;
            }
        }
        if self.changed(SETTINGS) && self.load_settings(false) {
            ch.settings = true;
        }
        if self.changed(VAULT) {
            self.load_secrets(false);
            ch.secrets = true;
        }
        ch
    }

    /// What changed on disk since the last look (another computer, through a
    /// synced folder).
    pub fn refresh(&self) -> Changes {
        let mut ch = std::mem::take(&mut *self.pending.lock().unwrap());
        ch.merge(self.detect());
        ch
    }

    /// Pick up changes from disk before making one, so it is made on top of them.
    fn catch_up(&self) {
        let ch = self.detect();
        if ch.any() {
            self.pending.lock().unwrap().merge(ch);
        }
    }

    // ---- accounts and settings ----------------------------------------------

    fn persist_accounts(&self, accounts: &[Account]) -> Result<()> {
        if !self.accounts_ok.load(Ordering::SeqCst) {
            return Err(anyhow!(
                "accounts.json in the data folder cannot be read right now"
            ));
        }
        let path = self.path(ACCOUNTS);
        write_json(&path, &accounts)?;
        self.record(ACCOUNTS, stamp(&path));
        self.accounts_known.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn accounts(&self) -> Vec<Account> {
        self.accounts.read().unwrap().clone()
    }

    pub fn account(&self, id: &str) -> Result<Account> {
        self.accounts
            .read()
            .unwrap()
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| anyhow!("account not found"))
    }

    pub fn default_account(&self) -> Option<Account> {
        let list = self.accounts.read().unwrap();
        list.iter()
            .find(|a| a.is_default && a.enabled)
            .or_else(|| list.iter().find(|a| a.enabled))
            .cloned()
    }

    pub fn save_account(&self, input: AccountInput) -> Result<Account> {
        self.catch_up();
        let mut list = self.accounts.write().unwrap();
        let is_new = input
            .id
            .as_deref()
            .is_none_or(|id| !list.iter().any(|a| a.id == id));
        let id = input
            .id
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        // A new account, or one switching between password and browser sign-in,
        // has no usable secret stored yet.
        let method_changed = list.iter().any(|a| a.id == id && a.oauth != input.oauth);
        let trusted_senders = match input.trusted_senders.clone() {
            Some(v) => normalize_senders(v),
            None => list
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.trusted_senders.clone())
                .unwrap_or_default(),
        };
        if (is_new || method_changed) && input.password.is_empty() {
            return Err(anyhow!("password required"));
        }
        let account = Account {
            id: id.clone(),
            email: input.email.trim().to_string(),
            name: if input.name.trim().is_empty() {
                input.email.trim().to_string()
            } else {
                input.name.trim().to_string()
            },
            display_name: input.display_name.trim().to_string(),
            color: input.color,
            imap: input.imap,
            smtp: input.smtp,
            signature: input.signature,
            save_sent: input.save_sent,
            enabled: input.enabled,
            is_default: list.is_empty() || list.iter().any(|a| a.id == id && a.is_default),
            oauth: input.oauth.clone(),
            trusted_senders,
        };
        if !input.password.is_empty() {
            self.set_password(&id, &input.password)?;
        }
        let mut next = list.clone();
        match next.iter_mut().find(|a| a.id == id) {
            Some(slot) => *slot = account.clone(),
            None => next.push(account.clone()),
        }
        self.persist_accounts(&next)?;
        *list = next;
        Ok(account)
    }

    /// Accounts brought from a file or another program, ids as given; their
    /// passwords are stored separately, if there are any.
    pub fn add_accounts(&self, new: Vec<Account>) -> Result<()> {
        self.catch_up();
        let mut list = self.accounts.write().unwrap();
        let mut next = list.clone();
        for mut a in new {
            if next.iter().any(|b| b.id == a.id) {
                return Err(anyhow!("account {} already exists", a.id));
            }
            a.is_default = next.is_empty();
            next.push(a);
        }
        self.persist_accounts(&next)?;
        *list = next;
        Ok(())
    }

    /// Always (or no longer) load remote images from `address` in this account.
    pub fn set_trusted_sender(&self, id: &str, address: &str, trusted: bool) -> Result<Account> {
        self.catch_up();
        let mut list = self.accounts.write().unwrap();
        let mut next = list.clone();
        let acc = next
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or_else(|| anyhow!("account not found"))?;
        let address = address.trim().to_lowercase();
        acc.trusted_senders.retain(|a| *a != address);
        if trusted && address.contains('@') {
            acc.trusted_senders.push(address);
            acc.trusted_senders.sort();
        }
        let acc = acc.clone();
        self.persist_accounts(&next)?;
        *list = next;
        Ok(acc)
    }

    pub fn delete_account(&self, id: &str) -> Result<()> {
        self.catch_up();
        let mut list = self.accounts.write().unwrap();
        let mut next = list.clone();
        let was_default = next.iter().any(|a| a.id == id && a.is_default);
        next.retain(|a| a.id != id);
        if was_default {
            if let Some(first) = next.first_mut() {
                first.is_default = true;
            }
        }
        self.persist_accounts(&next)?;
        *list = next;
        drop(list);
        self.delete_password(id);
        Ok(())
    }

    pub fn set_default(&self, id: &str) -> Result<()> {
        self.catch_up();
        let mut list = self.accounts.write().unwrap();
        let mut next = list.clone();
        for a in next.iter_mut() {
            a.is_default = a.id == id;
        }
        self.persist_accounts(&next)?;
        *list = next;
        Ok(())
    }

    pub fn reorder(&self, ids: &[String]) -> Result<()> {
        self.catch_up();
        let mut list = self.accounts.write().unwrap();
        let mut next = list.clone();
        next.sort_by_key(|a| ids.iter().position(|i| *i == a.id).unwrap_or(usize::MAX));
        self.persist_accounts(&next)?;
        *list = next;
        Ok(())
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn set_settings(&self, s: Settings) -> Result<()> {
        let path = self.path(SETTINGS);
        write_json(&path, &s)?;
        self.record(SETTINGS, stamp(&path));
        *self.settings.write().unwrap() = s;
        Ok(())
    }

    // ---- the data folder ------------------------------------------------------

    /// Use another data folder. With `carry` this one's files are copied there
    /// (it must have none of its own) and then removed here.
    pub fn use_dir(&self, dir: &Path, carry: bool) -> Result<()> {
        let old = self.dir();
        if same_dir(&old, dir) {
            return Ok(());
        }
        let (from, to) = (old.join(CONFIG), dir.join(CONFIG));
        fs::create_dir_all(&to).with_context(|| format!("create {}", to.display()))?;
        let mut carried = Vec::new();
        if carry {
            if accounts_in(dir).is_some() {
                return Err(anyhow!("this folder already has Vistivka data"));
            }
            for f in DATA_FILES {
                if from.join(f).exists() {
                    fs::copy(from.join(f), to.join(f))
                        .with_context(|| format!("copy {f} to {}", to.display()))?;
                    carried.push(f);
                }
            }
        }
        save_location(&self.local, &self.default_dir, dir)?;
        for f in carried {
            let _ = fs::remove_file(from.join(f));
        }
        let _ = fs::remove_dir(&from);
        *self.dir.write().unwrap() = dir.to_path_buf();
        self.stamps.lock().unwrap().clear();
        self.load_accounts(true);
        self.load_settings(true);
        self.load_secrets(true);
        Ok(())
    }

    // ---- passwords ---------------------------------------------------------

    /// "none", "locked" (sealed, master password not entered here) or "set".
    pub fn master_state(&self) -> &'static str {
        match &*self.secrets.read().unwrap() {
            Secrets::System => "none",
            Secrets::Locked => "locked",
            Secrets::Open { .. } => "set",
        }
    }

    /// Called with the account list locked, after `catch_up`.
    fn set_password(&self, id: &str, password: &str) -> Result<()> {
        let mut sec = self.secrets.write().unwrap();
        match &mut *sec {
            Secrets::System => self.system_set(id, password),
            Secrets::Locked => Err(anyhow!(LOCKED)),
            Secrets::Open { key, kdf, map } => {
                let mut next = map.clone();
                next.insert(id.to_string(), password.to_string());
                self.write_vault(key, kdf, &next)?;
                *map = next;
                Ok(())
            }
        }
    }

    pub fn password(&self, id: &str) -> Result<String> {
        match &*self.secrets.read().unwrap() {
            Secrets::System => self.system_get(id),
            Secrets::Locked => Err(anyhow!(LOCKED)),
            // An account added on a computer that has no master password yet
            // keeps its password there.
            Secrets::Open { map, .. } => {
                map.get(id).cloned().map_or_else(|| self.system_get(id), Ok)
            }
        }
    }

    /// A notification channel's or AI connection's token ("channel:<id>",
    /// "ai:<id>"), kept like account passwords.
    pub fn secret(&self, key: &str) -> Result<String> {
        self.password(key)
    }

    /// Store such a token; an empty one is removed.
    pub fn set_secret(&self, key: &str, value: &str) -> Result<()> {
        self.catch_up();
        if value.is_empty() {
            self.delete_password(key);
            Ok(())
        } else {
            self.set_password(key, value)
        }
    }

    fn delete_password(&self, id: &str) {
        self.system_delete(id);
        let mut sec = self.secrets.write().unwrap();
        if let Secrets::Open { key, kdf, map } = &mut *sec {
            if map.contains_key(id) {
                let mut next = map.clone();
                next.remove(id);
                if self.write_vault(key, kdf, &next).is_ok() {
                    *map = next;
                }
            }
        }
    }

    fn write_vault(&self, key: &Key, kdf: &Kdf, map: &HashMap<String, String>) -> Result<()> {
        let path = self.path(VAULT);
        write_json(&path, &vault::seal(key, kdf, map)?)?;
        self.record(VAULT, stamp(&path));
        Ok(())
    }

    /// Seal every account's secret with a new master password (to set it or to
    /// change it). Slow on purpose: call off the UI thread.
    /// The names of every secret the settings refer to.
    fn secret_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.accounts().into_iter().map(|a| a.id).collect();
        let settings = self.settings();
        ids.extend(
            settings
                .channels
                .iter()
                .map(|c| format!("channel:{}", c.id)),
        );
        ids.extend(settings.ai.iter().map(|a| format!("ai:{}", a.id)));
        ids.push(crate::mcp::TOKEN_KEY.to_string());
        ids.push(crate::mcp_auth::STORE_KEY.to_string());
        // Server address books and calendars, and the passwords of secret keys.
        ids.extend(dav_secret_ids(
            &self.config_file(CONTACTS),
            "books",
            "carddav",
        ));
        ids.extend(dav_secret_ids(
            &self.config_file(CALENDAR),
            "calendars",
            "caldav",
        ));
        ids.extend(crate::pgpmail::secret_ids(&self.config_file(PGP)));
        ids
    }

    pub fn set_master(&self, password: &str) -> Result<()> {
        self.catch_up();
        let ids = self.secret_ids();
        let kdf = vault::new_kdf()?;
        let key = vault::derive(password, &kdf)?;
        let mut sec = self.secrets.write().unwrap();
        let mut map = match &*sec {
            Secrets::Locked => return Err(anyhow!(LOCKED)),
            Secrets::Open { map, .. } => map.clone(),
            Secrets::System => HashMap::new(),
        };
        for id in &ids {
            if !map.contains_key(id) {
                if let Ok(p) = self.system_get(id) {
                    map.insert(id.clone(), p);
                }
            }
        }
        self.write_vault(&key, &kdf, &map)?;
        self.remember_key(&key);
        for id in map.keys() {
            self.system_delete(id);
        }
        *sec = Secrets::Open { key, kdf, map };
        Ok(())
    }

    /// Open the sealed secrets on this computer. Ok(false): wrong password.
    pub fn unlock(&self, password: &str) -> Result<bool> {
        let path = self.path(VAULT);
        let st = stamp(&path);
        let Read::Ok(sealed) = read_file::<Sealed>(&path) else {
            return Err(anyhow!("no sealed passwords in the data folder"));
        };
        let key = vault::derive(password, &sealed.kdf)?;
        let Some(map) = vault::open(&key, &sealed) else {
            return Ok(false);
        };
        self.remember_key(&key);
        // Copies this computer kept before the master password existed.
        for id in map.keys() {
            self.system_delete(id);
        }
        *self.secrets.write().unwrap() = Secrets::Open {
            key,
            kdf: sealed.kdf,
            map,
        };
        self.record(VAULT, st);
        Ok(true)
    }

    /// The master password is forgotten: drop the sealed secrets. Each account's
    /// password is entered again and kept in the credential store.
    pub fn reset_master(&self) -> Result<()> {
        let path = self.path(VAULT);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        self.forget_key();
        *self.secrets.write().unwrap() = Secrets::System;
        self.record(VAULT, None);
        Ok(())
    }

    // ---- this computer's credential store ------------------------------------

    fn entry(&self, name: &str) -> keyring::Result<keyring::Entry> {
        keyring::Entry::new(&self.service, name)
    }

    fn fallback_path(&self) -> PathBuf {
        self.local.join("secrets.json")
    }

    fn fallback_read(&self) -> HashMap<String, String> {
        read_json(&self.fallback_path())
    }

    fn fallback_write(&self, map: &HashMap<String, String>) -> Result<()> {
        let path = self.fallback_path();
        write_json(&path, map)?;
        private(&path);
        Ok(())
    }

    fn system_set(&self, id: &str, password: &str) -> Result<()> {
        let keyring_ok = self
            .entry(id)
            .and_then(|e| e.set_password(password))
            .is_ok();
        let mut map = self.fallback_read();
        if keyring_ok {
            if map.remove(id).is_some() {
                self.fallback_write(&map)?;
            }
        } else {
            log::warn!("OS keyring unavailable, storing password in local file");
            map.insert(
                id.to_string(),
                base64::engine::general_purpose::STANDARD.encode(password),
            );
            self.fallback_write(&map)?;
        }
        Ok(())
    }

    /// Ask the keychain again after its prompt was refused: the person asked for it.
    pub fn ask_keychain_again(&self) {
        self.keychain_refused.store(false, Ordering::SeqCst);
    }

    fn system_get(&self, id: &str) -> Result<String> {
        let keyring = {
            let _turn = self
                .keychain_turn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.keychain_refused.load(Ordering::SeqCst) {
                Err(keyring::Error::NoStorageAccess("refused before".into()))
            } else {
                let got = self.entry(id).and_then(|e| e.get_password());
                if matches!(got, Err(keyring::Error::NoStorageAccess(_))) {
                    self.keychain_refused.store(true, Ordering::SeqCst);
                }
                got
            }
        };
        if let Ok(pw) = keyring {
            return Ok(pw);
        }
        if let Some(pw) = self
            .fallback_read()
            .get(id)
            .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
            .and_then(|b| String::from_utf8(b).ok())
        {
            return Ok(pw);
        }
        // Locked and its prompt refused: the secret is likely there. No keychain at all
        // (PlatformFailure) leaves the fallback file as the only store, so it is missing.
        match keyring {
            Err(keyring::Error::NoStorageAccess(_)) => Err(anyhow!(NO_ANSWER)),
            _ => Err(anyhow!("password not found")),
        }
    }

    fn system_delete(&self, id: &str) {
        if let Ok(e) = self.entry(id) {
            let _ = e.delete_credential();
        }
        let mut map = self.fallback_read();
        if map.remove(id).is_some() {
            let _ = self.fallback_write(&map);
        }
    }

    fn key_file(&self) -> PathBuf {
        self.local.join(KEY_ENTRY)
    }

    fn remember_key(&self, key: &Key) {
        let text = vault::encode_key(key);
        if self
            .entry(KEY_ENTRY)
            .and_then(|e| e.set_password(&text))
            .is_ok()
        {
            let _ = fs::remove_file(self.key_file());
        } else if fs::write(self.key_file(), &text).is_ok() {
            private(&self.key_file());
        }
    }

    fn remembered_key(&self) -> Option<Key> {
        self.entry(KEY_ENTRY)
            .and_then(|e| e.get_password())
            .ok()
            .or_else(|| fs::read_to_string(self.key_file()).ok())
            .and_then(|s| vault::decode_key(&s))
    }

    fn forget_key(&self) {
        if let Ok(e) = self.entry(KEY_ENTRY) {
            let _ = e.delete_credential();
        }
        let _ = fs::remove_file(self.key_file());
    }
}
