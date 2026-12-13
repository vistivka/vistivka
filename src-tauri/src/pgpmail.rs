//! OpenPGP in mail: the keys (`config/pgp.json` in the data folder; the
//! passwords of secret keys in the password store), letters out as PGP/MIME
//! (RFC 3156), and encrypted or signed letters read. A decrypted text is never
//! cached: it is decrypted again each time it is opened.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{anyhow, bail, Result};
use lettre::message::header::{ContentDisposition, ContentType};
use lettre::message::{MultiPart, SinglePart};
use mail_parser::MessageParser;
use pgp::composed::{SignedPublicKey, SignedSecretKey};
use pgp::types::Password;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

use crate::datafile::DataFile;
use crate::models::{Account, AttachmentInfo, MessageSummary, OutgoingMessage};
use crate::openpgp::{self as op, AnyKey, Checked, SigCheck};
use crate::smtp::Seal;
use crate::AppState;

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub const FILE: &str = "pgp.json";

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PgpFile {
    pub keys: Vec<StoredKey>,
    /// Sign new letters (when the mailbox has a key).
    pub sign: bool,
    /// Do not send one's own key along (the Autocrypt header).
    pub no_autocrypt: bool,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StoredKey {
    pub fingerprint: String,
    /// Armored.
    pub public: String,
    /// Armored, locked with its password; "" for someone else's key.
    pub secret: String,
    /// "generated", "file", "letter", "autocrypt", "wkd", "keys.openpgp.org".
    pub source: String,
    pub added: i64,
}

#[derive(Default)]
pub struct Pgp {
    file: DataFile<PgpFile>,
    /// Passwords known this session (fingerprint → password), the remembered
    /// ones included once used.
    typed: Mutex<HashMap<String, String>>,
}

fn path(state: &AppState) -> PathBuf {
    state.store.config_file(FILE)
}

fn secret_id(fpr: &str) -> String {
    format!("pgp:{fpr}")
}

/// The ids of the passwords this file keeps in the password store (for the
/// master password, which moves them into the data folder).
pub fn secret_ids(file: &std::path::Path) -> Vec<String> {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice::<PgpFile>(&b).ok())
        .map(|f| {
            f.keys
                .iter()
                .filter(|k| !k.secret.is_empty())
                .map(|k| secret_id(&k.fingerprint))
                .collect()
        })
        .unwrap_or_default()
}

fn changed(app: &AppHandle) {
    let _ = app.emit("pgp-changed", ());
}

// ---- the keyring ------------------------------------------------------------

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub fingerprint: String,
    pub user_ids: Vec<String>,
    pub emails: Vec<String>,
    pub name: String,
    /// Unix ms.
    pub created: i64,
    pub expires: Option<i64>,
    pub revoked: bool,
    pub expired: bool,
    pub algorithm: String,
    pub can_encrypt: bool,
    pub can_sign: bool,
    pub secret: bool,
    /// A secret key whose password is not known now.
    pub locked: bool,
    pub source: String,
    pub added: i64,
}

fn info(k: &SignedPublicKey, s: &StoredKey, locked: bool) -> KeyInfo {
    let now = op::now();
    let f = op::facts(k, now);
    KeyInfo {
        fingerprint: s.fingerprint.clone(),
        name: f
            .user_ids
            .first()
            .map(|u| op::uid_name(u))
            .unwrap_or_default(),
        user_ids: f.user_ids,
        emails: f.emails,
        created: f.created * 1000,
        expires: f.expires.map(|e| e * 1000),
        revoked: f.revoked,
        expired: f.expires.is_some_and(|e| e <= now),
        algorithm: f.algorithm,
        can_encrypt: f.can_encrypt,
        can_sign: f.can_sign,
        secret: !s.secret.is_empty(),
        locked,
        source: s.source.clone(),
        added: s.added,
    }
}

/// The keys, read: each stored key with its public key (and secret key).
struct Ring {
    stored: Vec<StoredKey>,
    public: Vec<SignedPublicKey>,
    secret: Vec<Option<SignedSecretKey>>,
}

impl Ring {
    fn of(keys: &[StoredKey]) -> Ring {
        let mut r = Ring {
            stored: Vec::new(),
            public: Vec::new(),
            secret: Vec::new(),
        };
        for s in keys {
            let Ok(p) = op::parse_public(&s.public) else {
                continue;
            };
            r.secret.push(
                Some(&s.secret)
                    .filter(|x| !x.is_empty())
                    .and_then(|x| op::parse_secret(x).ok()),
            );
            r.public.push(p);
            r.stored.push(s.clone());
        }
        r
    }

    fn index(&self, fpr: &str) -> Option<usize> {
        self.stored.iter().position(|s| s.fingerprint == fpr)
    }

    /// The newest key of an address, usable for `want` (own secret keys first).
    fn best(&self, email: &str, want: impl Fn(&op::Facts) -> bool, own: bool) -> Option<usize> {
        let email = email.trim().to_lowercase();
        let now = op::now();
        (0..self.public.len())
            .filter(|&i| !own || self.secret[i].is_some())
            .filter_map(|i| {
                let f = op::facts(&self.public[i], now);
                (f.emails.contains(&email) && want(&f)).then_some((
                    self.secret[i].is_some(),
                    f.created,
                    i,
                ))
            })
            .max()
            .map(|(_, _, i)| i)
    }

    /// The key a letter to `email` is encrypted to.
    fn to_encrypt(&self, email: &str) -> Option<usize> {
        self.best(email, |f| f.can_encrypt, false)
    }

    /// One's own key that signs letters from `email`.
    fn to_sign(&self, email: &str) -> Option<usize> {
        self.best(email, |f| f.can_sign, true)
    }
}

impl Pgp {
    fn read(&self, state: &AppState) -> PgpFile {
        self.file.read(&path(state), |f| f.clone())
    }

    fn ring(&self, state: &AppState) -> Ring {
        Ring::of(&self.read(state).keys)
    }

    /// The password of a secret key, if known: typed this session, remembered
    /// in the password store, or none needed.
    fn password(&self, state: &AppState, fpr: &str, sk: &SignedSecretKey) -> Option<String> {
        if let Some(p) = self.typed.lock().unwrap().get(fpr) {
            return Some(p.clone());
        }
        let found = state
            .store
            .secret(&secret_id(fpr))
            .ok()
            .filter(|p| !p.is_empty())
            .or_else(|| op::opens(sk, &Password::empty()).then(String::new))?;
        self.typed
            .lock()
            .unwrap()
            .insert(fpr.to_string(), found.clone());
        Some(found)
    }

    fn infos(&self, state: &AppState, ring: &Ring) -> Vec<KeyInfo> {
        (0..ring.public.len())
            .map(|i| {
                let locked = ring.secret[i].as_ref().is_some_and(|sk| {
                    self.password(state, &ring.stored[i].fingerprint, sk)
                        .is_none()
                });
                info(&ring.public[i], &ring.stored[i], locked)
            })
            .collect()
    }
}

/// Add keys (or a newer copy of known ones). A secret key keeps the public
/// key that was there; a public key never takes a secret key away.
fn add_keys(
    state: &AppState,
    keys: Vec<AnyKey>,
    source: &str,
) -> Result<(usize, usize, Vec<String>)> {
    let now = chrono::Utc::now().timestamp_millis();
    state.pgp.file.change(&path(state), |f| {
        let (mut added, mut updated, mut fprs) = (0, 0, Vec::new());
        for k in keys {
            let (fpr, public, secret) = match &k {
                AnyKey::Public(p) => (
                    op::fingerprint(&p.primary_key),
                    op::armor_public(p)?,
                    String::new(),
                ),
                AnyKey::Secret(s) => (
                    op::fingerprint(&s.primary_key),
                    op::armor_public(&op::public_of(s))?,
                    op::armor_secret(s)?,
                ),
            };
            match f.keys.iter_mut().find(|x| x.fingerprint == fpr) {
                Some(x) => {
                    if secret.is_empty() {
                        x.public = public;
                    } else {
                        x.secret = secret;
                    }
                    updated += 1;
                }
                None => {
                    f.keys.push(StoredKey {
                        fingerprint: fpr.clone(),
                        public,
                        secret,
                        source: source.to_string(),
                        added: now,
                    });
                    added += 1;
                }
            }
            fprs.push(fpr);
        }
        Ok((added, updated, fprs))
    })?
}

// ---- commands: keys ---------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PgpOverview {
    pub keys: Vec<KeyInfo>,
    pub sign: bool,
    pub autocrypt: bool,
}

#[tauri::command]
pub fn pgp_keys(state: State<'_, AppState>) -> PgpOverview {
    let f = state.pgp.read(&state);
    let ring = Ring::of(&f.keys);
    PgpOverview {
        keys: state.pgp.infos(&state, &ring),
        sign: f.sign,
        autocrypt: !f.no_autocrypt,
    }
}

#[tauri::command]
pub fn pgp_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    sign: bool,
    autocrypt: bool,
) -> CmdResult<()> {
    state
        .pgp
        .file
        .change(&path(&state), |f| {
            f.sign = sign;
            f.no_autocrypt = !autocrypt;
        })
        .map_err(err)?;
    changed(&app);
    Ok(())
}

/// A new key for a mailbox. Its password is made up and kept in the password
/// store; a backup copy gets a password of one's own (`pgp_export`).
#[tauri::command]
pub async fn pgp_generate(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> CmdResult<KeyInfo> {
    let account = state.store.account(&account_id).map_err(err)?;
    let password: String = {
        use rand::Rng;
        rand::thread_rng()
            .sample_iter(&rand::distributions::Alphanumeric)
            .take(32)
            .map(char::from)
            .collect()
    };
    let (name, email, pw) = (
        account.display_name.clone(),
        account.email.clone(),
        password.clone(),
    );
    let sk = tokio::task::spawn_blocking(move || op::generate(&name, &email, &pw))
        .await
        .map_err(err)?
        .map_err(err)?;
    let fpr = op::fingerprint(&sk.primary_key);
    state
        .store
        .set_secret(&secret_id(&fpr), &password)
        .map_err(err)?;
    state
        .pgp
        .typed
        .lock()
        .unwrap()
        .insert(fpr.clone(), password);
    add_keys(&state, vec![AnyKey::Secret(sk.clone())], "generated").map_err(err)?;
    changed(&app);
    Ok(info(
        &op::public_of(&sk),
        &StoredKey {
            fingerprint: fpr,
            secret: "yes".into(),
            source: "generated".into(),
            added: chrono::Utc::now().timestamp_millis(),
            ..Default::default()
        },
        false,
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub added: usize,
    pub updated: usize,
    /// The keys read, as they are now (a locked secret key asks for its password).
    pub keys: Vec<KeyInfo>,
}

/// Keys from a file (picked here when `file` and `text` are both missing) or
/// from text (pasted, or from a letter).
#[tauri::command]
pub async fn pgp_import(
    app: AppHandle,
    state: State<'_, AppState>,
    text: Option<String>,
    file: Option<String>,
    source: Option<String>,
) -> CmdResult<Option<Imported>> {
    let (data, source) = match (text, file) {
        (Some(t), _) => (t.into_bytes(), source.unwrap_or_else(|| "paste".into())),
        (None, file) => {
            let file = match file {
                Some(f) => PathBuf::from(f),
                None => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    app.dialog()
                        .file()
                        .add_filter("OpenPGP", &["asc", "gpg", "pgp", "key", "pub", "sec"])
                        .pick_file(move |p| {
                            let _ = tx.send(p);
                        });
                    match rx.await.ok().flatten() {
                        Some(p) => p.into_path().map_err(err)?,
                        None => return Ok(None),
                    }
                }
            };
            (
                tokio::fs::read(&file).await.map_err(err)?,
                "file".to_string(),
            )
        }
    };
    let keys = op::read_keys(&data).map_err(|_| "no-keys".to_string())?;
    if keys.is_empty() {
        return Err("no-keys".into());
    }
    let (added, updated, fprs) = add_keys(&state, keys, &source).map_err(err)?;
    changed(&app);
    let ring = state.pgp.ring(&state);
    let infos = state.pgp.infos(&state, &ring);
    Ok(Some(Imported {
        added,
        updated,
        keys: infos
            .into_iter()
            .filter(|k| fprs.contains(&k.fingerprint))
            .collect(),
    }))
}

/// Open a secret key with its password; `remember`: keep it in the password
/// store (else until Vistivka closes). False: not its password.
#[tauri::command]
pub async fn pgp_unlock(
    app: AppHandle,
    state: State<'_, AppState>,
    fingerprint: String,
    password: String,
    remember: bool,
) -> CmdResult<bool> {
    let ring = state.pgp.ring(&state);
    let i = ring.index(&fingerprint).ok_or("no-key")?;
    let sk = ring.secret[i].clone().ok_or("no-secret-key")?;
    let pw = password.clone();
    let ok = tokio::task::spawn_blocking(move || op::opens(&sk, &Password::from(pw.as_str())))
        .await
        .map_err(err)?;
    if !ok {
        return Ok(false);
    }
    if remember {
        state
            .store
            .set_secret(&secret_id(&fingerprint), &password)
            .map_err(err)?;
    }
    state
        .pgp
        .typed
        .lock()
        .unwrap()
        .insert(fingerprint, password);
    changed(&app);
    Ok(true)
}

#[tauri::command]
pub fn pgp_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    fingerprint: String,
) -> CmdResult<()> {
    state
        .pgp
        .file
        .change(&path(&state), |f| {
            f.keys.retain(|k| k.fingerprint != fingerprint)
        })
        .map_err(err)?;
    let _ = state.store.set_secret(&secret_id(&fingerprint), "");
    state.pgp.typed.lock().unwrap().remove(&fingerprint);
    changed(&app);
    Ok(())
}

/// A public key as text (to copy and send).
#[tauri::command]
pub fn pgp_public(state: State<'_, AppState>, fingerprint: String) -> CmdResult<String> {
    let f = state.pgp.read(&state);
    f.keys
        .iter()
        .find(|k| k.fingerprint == fingerprint)
        .map(|k| k.public.clone())
        .ok_or_else(|| "no-key".into())
}

/// Save a key to a file: the public key, or (`password` given) a backup of the
/// secret key locked with that password. None: the dialog was closed.
#[tauri::command]
pub async fn pgp_export(
    app: AppHandle,
    state: State<'_, AppState>,
    fingerprint: String,
    password: Option<String>,
    file: Option<String>,
) -> CmdResult<Option<String>> {
    let ring = state.pgp.ring(&state);
    let i = ring.index(&fingerprint).ok_or("no-key")?;
    let email = op::emails(&ring.public[i])
        .into_iter()
        .next()
        .unwrap_or_else(|| "key".into());
    let short = &fingerprint[fingerprint.len().saturating_sub(8)..];
    let (text, name) = match password.filter(|p| !p.is_empty()) {
        None => (
            ring.stored[i].public.clone(),
            format!("{email}-{short}.asc"),
        ),
        Some(new) => {
            let sk = ring.secret[i].clone().ok_or("no-secret-key")?;
            let old = state
                .pgp
                .password(&state, &fingerprint, &sk)
                .ok_or("locked")?;
            let k = tokio::task::spawn_blocking(move || {
                op::relock(
                    &sk,
                    &Password::from(old.as_str()),
                    &Password::from(new.as_str()),
                )
                .and_then(|k| op::armor_secret(&k))
            })
            .await
            .map_err(err)?
            .map_err(err)?;
            (k, format!("{email}-{short}-secret.asc"))
        }
    };
    let file = match file {
        Some(f) => PathBuf::from(f),
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .add_filter("OpenPGP", &["asc"])
                .set_file_name(&name)
                .save_file(move |p| {
                    let _ = tx.send(p);
                });
            match rx.await.ok().flatten() {
                Some(p) => p.into_path().map_err(err)?,
                None => return Ok(None),
            }
        }
    };
    tokio::fs::write(&file, text).await.map_err(err)?;
    Ok(Some(file.to_string_lossy().into_owned()))
}

/// Look for someone's key on the internet: their domain's Web Key Directory,
/// then keys.openpgp.org (it gives only addresses their owners confirmed).
/// Asks those servers about this one address; only when the user clicks.
#[tauri::command]
pub async fn pgp_lookup(
    app: AppHandle,
    state: State<'_, AppState>,
    email: String,
) -> CmdResult<Option<KeyInfo>> {
    let email = email.trim().to_lowercase();
    let mut tries: Vec<(String, &str)> = Vec::new();
    // Tests point this at a local server; release builds ask the real ones.
    let test_server = cfg!(debug_assertions)
        .then(|| std::env::var("VISTIVKA_KEYSERVER").ok())
        .flatten();
    match &test_server {
        Some(base) => tries.push((
            format!("{base}/vks/v1/by-email/{}", crate::net::url_encode(&email)),
            "keys.openpgp.org",
        )),
        None => {
            if let Some(urls) = op::wkd_urls(&email) {
                tries.extend(urls.into_iter().map(|u| (u, "wkd")));
            }
            tries.push((
                format!(
                    "https://keys.openpgp.org/vks/v1/by-email/{}",
                    crate::net::url_encode(&email)
                ),
                "keys.openpgp.org",
            ));
        }
    }
    for (url, source) in tries {
        let Ok(r) =
            crate::net::http_full("GET", &url, &[], None, std::time::Duration::from_secs(15)).await
        else {
            continue;
        };
        if r.status != 200 {
            continue;
        }
        let Ok(keys) = op::read_keys(&r.data) else {
            continue;
        };
        let keys: Vec<AnyKey> = keys
            .into_iter()
            .filter(|k| matches!(k, AnyKey::Public(p) if op::emails(p).contains(&email)))
            .collect();
        if keys.is_empty() {
            continue;
        }
        let (_, _, fprs) = add_keys(&state, keys, source).map_err(err)?;
        changed(&app);
        let ring = state.pgp.ring(&state);
        return Ok(state
            .pgp
            .infos(&state, &ring)
            .into_iter()
            .find(|k| fprs.contains(&k.fingerprint)));
    }
    Ok(None)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposeKeys {
    /// The key that signs letters from this mailbox.
    pub own: Option<KeyInfo>,
    /// Addresses without a key to encrypt to.
    pub missing: Vec<String>,
    pub sign_default: bool,
}

/// What encrypting and signing a letter from this mailbox to these addresses needs.
#[tauri::command]
pub fn pgp_compose(
    state: State<'_, AppState>,
    account_id: String,
    to: String,
    cc: String,
    bcc: String,
) -> CmdResult<ComposeKeys> {
    let account = state.store.account(&account_id).map_err(err)?;
    let f = state.pgp.read(&state);
    let ring = Ring::of(&f.keys);
    let own = ring.to_sign(&account.email).map(|i| {
        let locked = ring.secret[i].as_ref().is_some_and(|sk| {
            state
                .pgp
                .password(&state, &ring.stored[i].fingerprint, sk)
                .is_none()
        });
        info(&ring.public[i], &ring.stored[i], locked)
    });
    let missing = [to, cc, bcc]
        .iter()
        .flat_map(|l| addresses(l))
        .filter(|a| ring.to_encrypt(a).is_none())
        .collect();
    Ok(ComposeKeys {
        sign_default: f.sign && own.is_some(),
        own,
        missing,
    })
}

fn addresses(list: &str) -> Vec<String> {
    crate::smtp::mailboxes(list)
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.email.to_string().to_lowercase())
        .collect()
}

// ---- letters out --------------------------------------------------------------

/// How a letter goes out: signed and/or encrypted as asked (errors
/// "pgp-no-own-key", "pgp-locked:<fingerprint>", "pgp-missing:<addresses>"),
/// with one's own key in the Autocrypt header.
pub fn seal(state: &AppState, account: &Account, msg: &OutgoingMessage) -> Result<Seal> {
    let f = state.pgp.read(state);
    let ring = Ring::of(&f.keys);
    let me = account.email.to_lowercase();
    let own = ring.to_sign(&me);
    let autocrypt = if f.no_autocrypt {
        None
    } else {
        own.and_then(|i| op::autocrypt_header(&me, &ring.public[i]).ok())
    };
    if !msg.sign && !msg.encrypt {
        return Ok(Seal {
            autocrypt,
            wrap: None,
        });
    }
    let signer = if msg.sign {
        let i = own.ok_or_else(|| anyhow!("pgp-no-own-key"))?;
        let sk = ring.secret[i]
            .clone()
            .ok_or_else(|| anyhow!("pgp-no-own-key"))?;
        let fpr = &ring.stored[i].fingerprint;
        let pw = state
            .pgp
            .password(state, fpr, &sk)
            .ok_or_else(|| anyhow!("pgp-locked:{fpr}"))?;
        Some((sk, pw))
    } else {
        None
    };
    let to = if msg.encrypt {
        let mut keys = Vec::new();
        let mut missing = Vec::new();
        for (list, hidden) in [(&msg.to, false), (&msg.cc, false), (&msg.bcc, true)] {
            for a in addresses(list) {
                match ring.to_encrypt(&a) {
                    Some(i) => keys.push((ring.public[i].clone(), hidden)),
                    None => missing.push(a),
                }
            }
        }
        if !missing.is_empty() {
            bail!("pgp-missing:{}", missing.join(","));
        }
        // To oneself as well, to read it in Sent.
        if let Some(i) = ring.to_encrypt(&me) {
            keys.push((ring.public[i].clone(), false));
        }
        Some(keys)
    } else {
        None
    };
    Ok(Seal {
        autocrypt,
        wrap: Some(Box::new(move |content| protect(content, signer, to))),
    })
}

fn ctype(s: &str) -> Result<ContentType> {
    ContentType::parse(s).map_err(|e| anyhow!("{e}"))
}

/// The letter's content signed (multipart/signed) or encrypted
/// (multipart/encrypted, signed inside when `signer` is given).
pub fn protect(
    content: MultiPart,
    signer: Option<(SignedSecretKey, String)>,
    to: Option<Vec<(SignedPublicKey, bool)>>,
) -> Result<MultiPart> {
    let entity = content.formatted();
    match to {
        Some(keys) => {
            let refs: Vec<(&SignedPublicKey, bool)> = keys.iter().map(|(k, h)| (k, *h)).collect();
            let armored = op::encrypt(
                entity,
                &refs,
                signer
                    .as_ref()
                    .map(|(k, p)| (k, Password::from(p.as_str()))),
            )?;
            Ok(MultiPart::encrypted("application/pgp-encrypted".into())
                .singlepart(
                    SinglePart::builder()
                        .header(ctype("application/pgp-encrypted")?)
                        .body(String::from("Version: 1\r\n")),
                )
                .singlepart(
                    SinglePart::builder()
                        .header(ctype("application/octet-stream; name=\"encrypted.asc\"")?)
                        .header(ContentDisposition::inline_with_name("encrypted.asc"))
                        .body(armored),
                ))
        }
        None => {
            let (sk, pw) = signer.ok_or_else(|| anyhow!("nothing to sign with"))?;
            // The line break after the part belongs to the boundary that
            // follows it (RFC 2046): what is signed ends before it.
            let signed = entity.strip_suffix(b"\r\n").unwrap_or(&entity);
            let sig = op::sign_detached(signed, &sk, &Password::from(pw.as_str()))?;
            Ok(
                MultiPart::signed("application/pgp-signature".into(), "pgp-sha256".into())
                    .multipart(content)
                    .singlepart(
                        SinglePart::builder()
                            .header(ctype("application/pgp-signature; name=\"signature.asc\"")?)
                            .header(ContentDisposition::attachment("signature.asc"))
                            .body(sig),
                    ),
            )
        }
    }
}

// ---- letters in ---------------------------------------------------------------

/// Why an encrypted letter did not open.
#[derive(Debug, PartialEq)]
pub enum Problem {
    /// The secret key that opens it needs its password.
    Locked(String),
    /// For keys that are not here (their ids).
    NoKey(Vec<String>),
    Broken(String),
}

/// A letter's OpenPGP, opened.
#[derive(Default)]
pub struct Opened {
    pub encrypted: bool,
    pub problem: Option<Problem>,
    /// The decrypted MIME part (PGP/MIME).
    pub entity: Option<Vec<u8>>,
    /// The text, decrypted or with its clear signature taken off (OpenPGP
    /// inside the text itself).
    pub text: Option<String>,
    pub signatures: Vec<SigCheck>,
    /// Keys that came with it (attached, or in the Autocrypt header).
    pub found: Vec<SignedPublicKey>,
}

/// Line breaks as CRLF (signatures are made over that form).
fn crlf(b: &[u8]) -> Cow<'_, [u8]> {
    let lone = b
        .iter()
        .enumerate()
        .any(|(i, &c)| c == b'\n' && (i == 0 || b[i - 1] != b'\r'));
    if !lone {
        return Cow::Borrowed(b);
    }
    let mut out = Vec::with_capacity(b.len() + b.len() / 40);
    for (i, &c) in b.iter().enumerate() {
        if c == b'\n' && (i == 0 || b[i - 1] != b'\r') {
            out.push(b'\r');
        }
        out.push(c);
    }
    Cow::Owned(out)
}

fn ctype_of(p: &mail_parser::MessagePart<'_>) -> (String, String) {
    p.content_type()
        .map(|c| {
            (
                format!("{}/{}", c.ctype(), c.subtype().unwrap_or_default()).to_ascii_lowercase(),
                c.attribute("protocol")
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            )
        })
        .unwrap_or_default()
}

fn found_keys(msg: &mail_parser::Message<'_>, from: &str) -> Vec<SignedPublicKey> {
    let mut out: Vec<SignedPublicKey> = Vec::new();
    if let Some(h) = msg.headers().get("Autocrypt") {
        if let Some(k) = op::autocrypt_key(&String::from_utf8_lossy(h.raw_value()), from) {
            out.push(k);
        }
    }
    for p in msg.parts() {
        let (ct, _) = ctype_of(&p);
        let name = p.attachment_name().unwrap_or_default().to_ascii_lowercase();
        let keyish = ct == "application/pgp-keys"
            || [".asc", ".pub", ".key", ".gpg"]
                .iter()
                .any(|e| name.ends_with(e));
        if !keyish || p.decoded_len() > 1 << 20 {
            continue;
        }
        for k in op::read_keys(&p.decoded()).unwrap_or_default() {
            if let AnyKey::Public(k) = k {
                out.push(k);
            }
        }
    }
    let mut seen = Vec::new();
    out.retain(|k| {
        let f = op::fingerprint(&k.primary_key);
        let new = !seen.contains(&f);
        seen.push(f);
        new
    });
    out
}

/// The text with its OpenPGP block put in place of `block`.
fn replace_block(text: &str, block: &str, with: &str) -> String {
    match text.find(block) {
        Some(i) => format!("{}{}{}", &text[..i], with, &text[i + block.len()..]),
        None => with.to_string(),
    }
}

fn clear_signed_block(text: &str) -> Option<&str> {
    let i = text.find("-----BEGIN PGP SIGNED MESSAGE-----")?;
    let end = "-----END PGP SIGNATURE-----";
    let j = text[i..].find(end)?;
    Some(&text[i..i + j + end.len()])
}

/// The signatures of a multipart/signed part, checked.
fn signed_part(
    p: &mail_parser::MessagePart<'_>,
    ring: &[SignedPublicKey],
) -> Option<Vec<SigCheck>> {
    let mut kids = p.children();
    let (data, sig) = (kids.next()?, kids.next()?);
    let armored = String::from_utf8_lossy(&sig.decoded()).into_owned();
    op::verify_detached(&crlf(data.raw()), &armored, ring).ok()
}

/// A MIME part that is itself multipart/signed (signed, then encrypted apart).
fn signed_entity(entity: &[u8], ring: &[SignedPublicKey]) -> Vec<SigCheck> {
    let Some(m) = MessageParser::default().parse(entity) else {
        return Vec::new();
    };
    let root = m.root_part();
    match ctype_of(&root) {
        (ct, proto) if ct == "multipart/signed" && proto == "application/pgp-signature" => {
            signed_part(&root, ring).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Open a letter's OpenPGP: decrypt it with the secret keys whose password is
/// known (`secret`: fingerprint, key, password), check its signatures against
/// `public`, and find the keys that came with it.
pub fn open_mail(
    raw: &[u8],
    from: &str,
    public: &[SignedPublicKey],
    secret: &[(String, SignedSecretKey, Option<String>)],
) -> Opened {
    let mut out = Opened::default();
    let Some(msg) = MessageParser::default().parse(raw) else {
        out.problem = Some(Problem::Broken("cannot parse the letter".into()));
        return out;
    };
    out.found = found_keys(&msg, from);
    let text: String = msg.text_bodies().collect::<Vec<_>>().join("\n");

    // Encrypted: PGP/MIME, or a block in the text.
    let mime = msg.parts().find_map(|p| {
        let (ct, proto) = ctype_of(&p);
        (ct == "multipart/encrypted" && proto == "application/pgp-encrypted")
            .then(|| {
                p.children()
                    .nth(1)
                    .map(|c| String::from_utf8_lossy(&c.decoded()).into_owned())
            })
            .flatten()
    });
    let inline = op::blocks(&text, &["MESSAGE"]).into_iter().next();
    if let Some(armored) = mime.clone().or(inline.clone()) {
        out.encrypted = true;
        let recipients = match op::recipients(&armored) {
            Ok(r) => r,
            Err(e) => {
                out.problem = Some(Problem::Broken(format!("{e}")));
                return out;
            }
        };
        let mine: Vec<&(String, SignedSecretKey, Option<String>)> = secret
            .iter()
            .filter(|(_, sk, _)| op::is_for(sk, &recipients))
            .collect();
        if mine.is_empty() {
            out.problem = Some(Problem::NoKey(
                recipients
                    .into_iter()
                    .filter(|r| r.chars().any(|c| c != '0'))
                    .collect(),
            ));
            return out;
        }
        let ready: Vec<(&SignedSecretKey, Password)> = mine
            .iter()
            .filter_map(|(_, sk, pw)| pw.as_ref().map(|p| (sk, Password::from(p.as_str()))))
            .collect();
        if ready.is_empty() {
            out.problem = Some(Problem::Locked(mine[0].0.clone()));
            return out;
        }
        match op::decrypt(&armored, &ready, public) {
            Ok(plain) => {
                out.signatures = plain.signatures;
                if mime.is_some() {
                    out.signatures.extend(signed_entity(&plain.data, public));
                    out.entity = Some(plain.data);
                } else {
                    let clear = String::from_utf8_lossy(&plain.data).replace("\r\n", "\n");
                    out.text = Some(replace_block(
                        &text,
                        inline.as_deref().unwrap_or_default(),
                        &clear,
                    ));
                }
            }
            Err(e) => {
                let named = secret
                    .iter()
                    .any(|(_, sk, _)| op::is_named_for(sk, &recipients));
                out.problem = Some(match mine.iter().find(|(_, _, pw)| pw.is_none()) {
                    Some((fpr, ..)) => Problem::Locked(fpr.clone()),
                    // Only an unnamed recipient might have been us: it was not.
                    None if !named => Problem::NoKey(
                        recipients
                            .iter()
                            .filter(|r| r.chars().any(|c| c != '0'))
                            .cloned()
                            .collect(),
                    ),
                    None => Problem::Broken(format!("{e}")),
                });
            }
        }
        return out;
    }

    // Signed: PGP/MIME, or clear-signed text.
    for p in msg.parts() {
        let (ct, proto) = ctype_of(&p);
        if ct == "multipart/signed" && proto == "application/pgp-signature" {
            out.signatures = signed_part(&p, public).unwrap_or_default();
            return out;
        }
    }
    if let Some(block) = clear_signed_block(&text) {
        if let Ok((signed, checks)) = op::verify_cleartext(block, public) {
            out.signatures = checks;
            out.text = Some(replace_block(&text, block, signed.trim_end()));
        }
    }
    out
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SigView {
    /// "good", "bad" or "unknown".
    pub status: String,
    pub key: Option<KeyInfo>,
    /// The key id or fingerprint the signature names (for an unknown key).
    pub key_id: String,
    pub created: Option<i64>,
    /// The key is the sender's (its addresses have the From address).
    pub sender_ok: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundKey {
    pub key: KeyInfo,
    pub armored: String,
    /// Already in the list.
    pub known: bool,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PgpView {
    pub encrypted: bool,
    /// "", "locked", "no-key" or "broken".
    pub problem: String,
    /// The error text, or the key ids it is encrypted to.
    pub detail: String,
    /// The key that needs its password.
    pub key: Option<KeyInfo>,
    pub html: Option<String>,
    pub text: Option<String>,
    pub attachments: Vec<AttachmentInfo>,
    pub has_remote: bool,
    /// The subject inside the encryption (Thunderbird shows "..." outside).
    pub subject: Option<String>,
    pub signatures: Vec<SigView>,
    pub found: Vec<FoundKey>,
}

fn secrets_known(state: &AppState, ring: &Ring) -> Vec<(String, SignedSecretKey, Option<String>)> {
    (0..ring.public.len())
        .filter_map(|i| {
            let sk = ring.secret[i].clone()?;
            let fpr = ring.stored[i].fingerprint.clone();
            let pw = state.pgp.password(state, &fpr, &sk);
            Some((fpr, sk, pw))
        })
        .collect()
}

/// Read a letter's OpenPGP: decrypt, check signatures, list the keys it brought.
#[tauri::command]
pub async fn pgp_open(state: State<'_, AppState>, message_id: i64) -> CmdResult<PgpView> {
    let s = state
        .db
        .summary(message_id)
        .map_err(err)?
        .ok_or("message not found")?;
    let raw = crate::commands::fetch_raw(&state, &s.account_id, &s.folder, s.uid)
        .await
        .map_err(err)?;
    let ring = state.pgp.ring(&state);
    let secret = secrets_known(&state, &ring);
    let public = ring.public.clone();
    let from = s.from.address.clone();
    let opened = tokio::task::spawn_blocking(move || open_mail(&raw, &from, &public, &secret))
        .await
        .map_err(err)?;
    let infos = state.pgp.infos(&state, &ring);
    let mut v = PgpView {
        encrypted: opened.encrypted,
        ..Default::default()
    };
    match opened.problem {
        Some(Problem::Locked(fpr)) => {
            v.problem = "locked".into();
            v.key = infos.iter().find(|k| k.fingerprint == fpr).cloned();
        }
        Some(Problem::NoKey(ids)) => {
            v.problem = "no-key".into();
            v.detail = ids.join(", ");
        }
        Some(Problem::Broken(e)) => {
            v.problem = "broken".into();
            v.detail = e;
        }
        None => {}
    }
    if let Some(entity) = &opened.entity {
        if let Ok(full) = crate::mailparse::parse_full(entity) {
            v.html = full.body.html;
            v.text = full.body.text;
            v.attachments = full.body.attachments;
            v.has_remote = full.body.has_remote;
        }
        v.subject = protected_subject(entity);
    }
    if opened.text.is_some() {
        v.text = opened.text;
    }
    let from = s.from.address.to_lowercase();
    v.signatures = opened
        .signatures
        .iter()
        .map(|c| {
            let (status, idx, id) = match &c.checked {
                Checked::Good(i) => ("good", Some(*i), String::new()),
                Checked::Bad(i) => ("bad", Some(*i), String::new()),
                Checked::Unknown(id) => ("unknown", None, id.clone()),
            };
            let key = idx.and_then(|i| infos.get(i).cloned());
            SigView {
                status: status.into(),
                sender_ok: key.as_ref().is_some_and(|k| k.emails.contains(&from)),
                key_id: key.as_ref().map(|k| k.fingerprint.clone()).unwrap_or(id),
                key,
                created: c.created.map(|t| t * 1000),
            }
        })
        .collect();
    v.found = opened
        .found
        .iter()
        .filter_map(|k| {
            let fpr = op::fingerprint(&k.primary_key);
            let known = ring.index(&fpr);
            Some(FoundKey {
                key: info(
                    k,
                    &StoredKey {
                        fingerprint: fpr,
                        ..Default::default()
                    },
                    false,
                ),
                armored: op::armor_public(k).ok()?,
                known: known.is_some(),
            })
        })
        .collect();
    Ok(v)
}

/// Sign new letters from this mailbox? (The setting, and a key to sign with.)
pub fn sign_default(state: &AppState, account: &Account) -> bool {
    let f = state.pgp.read(state);
    f.sign && Ring::of(&f.keys).to_sign(&account.email).is_some()
}

/// An encrypted letter's body, decrypted (for the quote of an answer), if its
/// key's password is known now.
pub async fn decrypted_body(state: &AppState, s: &MessageSummary) -> Option<crate::db::Body> {
    let raw = crate::commands::fetch_raw(state, &s.account_id, &s.folder, s.uid)
        .await
        .ok()?;
    let ring = state.pgp.ring(state);
    let secret = secrets_known(state, &ring);
    let from = s.from.address.clone();
    let o = tokio::task::spawn_blocking(move || open_mail(&raw, &from, &ring.public, &secret))
        .await
        .ok()?;
    if let Some(e) = o.entity {
        return crate::mailparse::parse_full(&e).ok().map(|f| f.body);
    }
    o.text.map(|t| crate::db::Body {
        html: None,
        text: Some(t),
        attachments: Vec::new(),
        cc: Vec::new(),
        reply_to: Vec::new(),
        has_remote: false,
        invite: false,
        pgp: String::new(),
    })
}

/// The Subject inside an encrypted part (protected headers, as Thunderbird writes them).
fn protected_subject(entity: &[u8]) -> Option<String> {
    let m = MessageParser::default().parse(entity)?;
    m.root_part()
        .content_type()?
        .attribute("protected-headers")?;
    m.subject().map(str::to_string)
}

/// A letter as its attachments are read: the decrypted part of a PGP/MIME
/// encrypted letter, else the letter itself.
pub fn readable(state: &AppState, s: &MessageSummary, raw: Vec<u8>) -> Result<Vec<u8>> {
    let encrypted = state.db.body(s.id)?.is_some_and(|b| b.pgp == "encrypted");
    if !encrypted {
        return Ok(raw);
    }
    let ring = state.pgp.ring(state);
    let secret = secrets_known(state, &ring);
    let opened = open_mail(&raw, &s.from.address, &ring.public, &secret);
    match (opened.entity, opened.problem) {
        (Some(e), _) => Ok(e),
        (None, Some(Problem::Locked(_))) => bail!("pgp-locked"),
        (None, Some(p)) => bail!("pgp: {p:?}"),
        // An armored block in the text: the attachments are the letter's own.
        (None, None) => Ok(raw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> Account {
        serde_json::from_value(serde_json::json!({
            "id": "a1", "email": "alice@example.test", "name": "Alice", "displayName": "Alice", "color": "",
            "imap": {"host": "h", "port": 993, "security": "ssl", "username": "u"},
            "smtp": {"host": "h", "port": 465, "security": "ssl", "username": "u"}
        }))
        .unwrap()
    }

    fn out<'a>(to: &'a str, bcc: &'a str) -> crate::smtp::Outgoing<'a> {
        crate::smtp::Outgoing {
            to,
            cc: "",
            bcc,
            subject: "Тест PGP",
            html: "<p>Секретний <b>текст</b></p>",
            in_reply_to: None,
            references: None,
            attachments: vec![crate::smtp::OutAttachment {
                name: "звіт.txt".into(),
                content_type: "text/plain".into(),
                data: "дані".as_bytes().to_vec(),
            }],
        }
    }

    #[test]
    fn signed_letter_verifies_and_hides_its_signature() {
        let alice = op::generate("Alice", "alice@example.test", "pw").unwrap();
        let apub = op::public_of(&alice);
        let seal = Seal {
            autocrypt: Some(op::autocrypt_header("alice@example.test", &apub).unwrap()),
            wrap: Some(Box::new(move |c| {
                protect(c, Some((alice, "pw".into())), None)
            })),
        };
        let built =
            crate::smtp::build_sealed(&account(), out("bob@example.test", ""), seal).unwrap();
        let raw = String::from_utf8(built.raw.clone()).unwrap();
        assert!(raw.contains("multipart/signed"), "{raw}");
        assert!(
            raw.contains("protocol=\"application/pgp-signature\"")
                && raw.contains("micalg=\"pgp-sha256\"")
        );
        assert!(
            raw.lines().all(|l| l.len() <= 998),
            "no line longer than SMTP allows"
        );

        let o = open_mail(
            &built.raw,
            "alice@example.test",
            std::slice::from_ref(&apub),
            &[],
        );
        assert!(!o.encrypted && o.problem.is_none());
        assert_eq!(o.signatures.len(), 1);
        assert_eq!(o.signatures[0].checked, Checked::Good(0));
        // The key came along in the Autocrypt header.
        assert_eq!(o.found.len(), 1);
        // Line breaks turned to LF on the way (some servers): still good.
        let lf = String::from_utf8(built.raw.clone())
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(
            open_mail(
                lf.as_bytes(),
                "alice@example.test",
                std::slice::from_ref(&apub),
                &[]
            )
            .signatures[0]
                .checked,
            Checked::Good(0)
        );
        // Changed on the way: bad.
        let changed = raw.replacen(
            "Content-Type: text/plain; charset=utf-8",
            "Content-Type: text/plain; charset=utf-8 ",
            1,
        );
        assert_eq!(
            open_mail(
                changed.as_bytes(),
                "alice@example.test",
                std::slice::from_ref(&apub),
                &[]
            )
            .signatures[0]
                .checked,
            Checked::Bad(0)
        );

        // The reader: text and the real attachment, not signature.asc.
        let full = crate::mailparse::parse_full(&built.raw).unwrap();
        assert_eq!(full.body.pgp, "signed");
        assert!(full.body.html.unwrap().contains("Секретний"));
        let names: Vec<String> = full
            .body
            .attachments
            .iter()
            .map(|a| a.filename.clone())
            .collect();
        assert_eq!(names, vec!["звіт.txt"]);
    }

    #[test]
    fn encrypted_letter_opens_for_its_people_only() {
        let alice = op::generate("Alice", "alice@example.test", "pw").unwrap();
        let bob = op::generate("Bob", "bob@example.test", "").unwrap();
        let carol = op::generate("Carol", "carol@example.test", "").unwrap();
        let (apub, bpub, cpub) = (
            op::public_of(&alice),
            op::public_of(&bob),
            op::public_of(&carol),
        );
        let to = vec![
            (bpub.clone(), false),
            (cpub.clone(), true),
            (apub.clone(), false),
        ];
        let a2 = alice.clone();
        let seal = Seal {
            autocrypt: None,
            wrap: Some(Box::new(move |c| {
                protect(c, Some((a2, "pw".into())), Some(to))
            })),
        };
        let built = crate::smtp::build_sealed(
            &account(),
            out("bob@example.test", "carol@example.test"),
            seal,
        )
        .unwrap();
        let raw = String::from_utf8(built.raw.clone()).unwrap();
        assert!(
            raw.contains("multipart/encrypted")
                && raw.contains("protocol=\"application/pgp-encrypted\"")
        );
        assert!(
            !raw.contains("Секретний") && !raw.contains("звіт"),
            "nothing readable outside"
        );
        assert!(
            !raw.contains("carol@example.test"),
            "Bcc is not in the letter"
        );

        // The cached body shows nothing and no PGP parts.
        let full = crate::mailparse::parse_full(&built.raw).unwrap();
        assert_eq!(full.body.pgp, "encrypted");
        assert!(
            full.body.html.is_none()
                && full.body.text.is_none()
                && full.body.attachments.is_empty()
        );

        let ring = vec![apub.clone(), bpub.clone(), cpub.clone()];
        // Bob reads it; signed by Alice.
        let o = open_mail(
            &built.raw,
            "alice@example.test",
            &ring,
            &[("B".into(), bob.clone(), Some(String::new()))],
        );
        assert!(o.encrypted && o.problem.is_none(), "{:?}", o.problem);
        assert_eq!(o.signatures[0].checked, Checked::Good(0));
        let inner = crate::mailparse::parse_full(o.entity.as_ref().unwrap()).unwrap();
        assert!(inner.body.html.unwrap().contains("Секретний <b>текст</b>"));
        assert_eq!(inner.body.attachments[0].filename, "звіт.txt");
        assert_eq!(
            crate::mailparse::attachment(
                o.entity.as_ref().unwrap(),
                inner.body.attachments[0].index
            )
            .unwrap()
            .2,
            "дані".as_bytes()
        );
        // Carol (Bcc, not named) reads it too; Alice from Sent, with her password.
        assert!(open_mail(
            &built.raw,
            "",
            &ring,
            &[("C".into(), carol, Some(String::new()))]
        )
        .entity
        .is_some());
        assert!(open_mail(
            &built.raw,
            "",
            &ring,
            &[("A".into(), alice.clone(), Some("pw".into()))]
        )
        .entity
        .is_some());
        // Alice without her password: asked for it. A wrong one: asked again.
        let locked = open_mail(&built.raw, "", &ring, &[("A".into(), alice.clone(), None)]);
        assert_eq!(locked.problem, Some(Problem::Locked("A".into())));
        // Someone else: no key.
        let dave = op::generate("Dave", "dave@example.test", "").unwrap();
        let o = open_mail(
            &built.raw,
            "",
            &ring,
            &[("D".into(), dave, Some(String::new()))],
        );
        assert!(
            matches!(o.problem, Some(Problem::NoKey(ids)) if ids.len() == 2),
            "two named recipients"
        );
    }

    #[test]
    fn text_with_openpgp_inside() {
        let bob = op::generate("Bob", "bob@example.test", "").unwrap();
        let bpub = op::public_of(&bob);
        let armored =
            op::encrypt("Таємниця\r\n".as_bytes().to_vec(), &[(&bpub, false)], None).unwrap();
        let raw = format!(
            "From: a@example.test\r\nTo: bob@example.test\r\nSubject: x\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHi,\r\n{}\r\nbye\r\n",
            armored.replace('\n', "\r\n")
        );
        assert_eq!(
            crate::mailparse::parse_full(raw.as_bytes())
                .unwrap()
                .body
                .pgp,
            "encrypted"
        );
        let o = open_mail(
            raw.as_bytes(),
            "",
            &[],
            &[("B".into(), bob.clone(), Some(String::new()))],
        );
        let text = o.text.unwrap();
        assert!(
            text.starts_with("Hi,")
                && text.contains("Таємниця")
                && text.trim_end().ends_with("bye"),
            "{text}"
        );
        assert!(!text.contains("BEGIN PGP"));

        let clear = pgp::composed::CleartextSignedMessage::sign(
            rand::thread_rng(),
            "Signed words\n",
            &Box::new(op::signing_key(&bob, op::now())),
            &Password::empty(),
        )
        .unwrap()
        .to_armored_string(pgp::composed::ArmorOptions::default())
        .unwrap();
        let raw = format!(
            "Subject: s\r\nContent-Type: text/plain\r\n\r\n{}\r\n",
            clear.replace('\n', "\r\n")
        );
        assert_eq!(
            crate::mailparse::parse_full(raw.as_bytes())
                .unwrap()
                .body
                .pgp,
            "signed"
        );
        let o = open_mail(
            raw.as_bytes(),
            "bob@example.test",
            std::slice::from_ref(&bpub),
            &[],
        );
        assert_eq!(o.signatures[0].checked, Checked::Good(0));
        assert_eq!(o.text.unwrap().trim(), "Signed words");
    }

    #[test]
    fn keys_in_letters() {
        let k = op::generate("Ann", "ann@example.test", "").unwrap();
        let armored = op::armor_public(&op::public_of(&k)).unwrap();
        let raw = format!(
            "From: ann@example.test\r\nSubject: my key\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhere\r\n--b\r\nContent-Type: application/pgp-keys; name=\"ann.asc\"\r\nContent-Disposition: attachment; filename=\"ann.asc\"\r\n\r\n{}\r\n--b--\r\n",
            armored.replace('\n', "\r\n")
        );
        assert_eq!(
            crate::mailparse::parse_full(raw.as_bytes())
                .unwrap()
                .body
                .pgp,
            "key"
        );
        let o = open_mail(raw.as_bytes(), "ann@example.test", &[], &[]);
        assert_eq!(o.found.len(), 1);
        assert!(o.signatures.is_empty() && !o.encrypted);
    }

    #[test]
    fn crlf_only_where_missing() {
        assert_eq!(&*crlf(b"a\r\nb"), b"a\r\nb");
        assert_eq!(&*crlf(b"a\nb\r\nc\n"), b"a\r\nb\r\nc\r\n");
    }
}
