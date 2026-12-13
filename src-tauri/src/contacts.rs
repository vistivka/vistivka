//! The address book: people kept here and in CardDAV address books, in the
//! data folder's config/contacts.json (so it travels with the data folder).
//! CardDAV ones are synced every so often and right after a change here.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::dav::{self, Dav, Found, Kind, Put};
use crate::models::{AddressBook, Contact, Labeled, Person};
use crate::store::{self, Stamp, CONTACTS};
use crate::{vcard, AppState};

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The address book that lives only here (and in the data folder).
pub const LOCAL: &str = "local";
/// How often CardDAV address books are synced.
const EVERY: Duration = Duration::from_secs(15 * 60);

/// contacts.json.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Book {
    /// CardDAV address books (the local one is not listed).
    pub books: Vec<AddressBook>,
    pub people: Vec<Person>,
    /// Deleted here, still to delete on the server.
    pub gone: Vec<Gone>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Gone {
    pub book: String,
    pub href: String,
    pub etag: String,
}

struct Loaded {
    book: Book,
    path: PathBuf,
    stamp: Stamp,
    /// The file is there but could not be read (half-synced): not written over.
    bad: bool,
}

pub struct Contacts {
    file: Mutex<Option<Loaded>>,
    /// One sync at a time.
    syncing: tokio::sync::Mutex<()>,
}

impl Default for Contacts {
    fn default() -> Self {
        Self {
            file: Mutex::new(None),
            syncing: tokio::sync::Mutex::new(()),
        }
    }
}

impl Contacts {
    /// The file as it is on disk now (read again if it changed there).
    fn load<'a>(&self, slot: &'a mut Option<Loaded>, path: &Path) -> &'a mut Loaded {
        let st = store::stamp(path);
        let fresh = matches!(slot, Some(l) if l.path == path && l.stamp == st && !l.bad);
        if !fresh {
            let (book, bad) = match fs::read(path) {
                Err(_) => (Book::default(), false),
                Ok(b) => match serde_json::from_slice::<Book>(&b) {
                    Ok(v) => (v, false),
                    // Keep what we had; try again next time.
                    Err(_) => (
                        slot.as_ref()
                            .filter(|l| l.path == path)
                            .map(|l| l.book.clone())
                            .unwrap_or_default(),
                        true,
                    ),
                },
            };
            *slot = Some(Loaded {
                book,
                path: path.to_path_buf(),
                stamp: st,
                bad,
            });
        }
        slot.as_mut().unwrap()
    }

    pub fn read<T>(&self, path: &Path, f: impl FnOnce(&Book) -> T) -> T {
        let mut g = self.file.lock().unwrap();
        f(&self.load(&mut g, path).book)
    }

    pub fn change<T>(&self, path: &Path, f: impl FnOnce(&mut Book) -> T) -> Result<T> {
        let mut g = self.file.lock().unwrap();
        let l = self.load(&mut g, path);
        if l.bad {
            return Err(anyhow!(
                "contacts.json in the data folder cannot be read right now"
            ));
        }
        let mut book = l.book.clone();
        let out = f(&mut book);
        store::write_json(path, &book)?;
        l.book = book;
        l.stamp = store::stamp(path);
        Ok(out)
    }

    /// People whose name, organization or address has `query`: one entry per
    /// address, best matches first.
    pub fn search(&self, path: &Path, query: &str, limit: usize) -> Vec<Contact> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return vec![];
        }
        self.read(path, |b| {
            let mut hits: Vec<(u8, Contact)> = Vec::new();
            for p in &b.people {
                let name = p.name.to_lowercase();
                let rank =
                    if name.starts_with(&q) || name.split_whitespace().any(|w| w.starts_with(&q)) {
                        0
                    } else if name.contains(&q) || p.org.to_lowercase().contains(&q) {
                        1
                    } else {
                        2
                    };
                for e in &p.emails {
                    let addr = e.value.to_lowercase();
                    let r = if rank < 2 {
                        rank
                    } else if addr.starts_with(&q) {
                        0
                    } else if addr.contains(&q) {
                        1
                    } else {
                        continue;
                    };
                    hits.push((
                        r,
                        Contact {
                            name: p.name.clone(),
                            address: e.value.clone(),
                        },
                    ));
                }
            }
            hits.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()))
            });
            hits.into_iter().map(|h| h.1).take(limit).collect()
        })
    }

    /// Everyone, for the MCP search: (name, addresses, phones, organization, title).
    pub fn people(&self, path: &Path) -> Vec<Person> {
        self.read(path, |b| b.people.clone())
    }
}

/// The same person as an imported card: by UID, else by the first address,
/// else (no address at all) by name and first phone number.
fn same_person(x: &Person, c: &Person) -> bool {
    if !c.uid.is_empty() && x.uid == c.uid {
        return true;
    }
    let first = |p: &Person| p.emails.first().map(|e| e.value.trim().to_lowercase());
    if let Some(a) = first(c) {
        return first(x).as_ref() == Some(&a);
    }
    let digits = |p: &Person| {
        p.phones.first().map(|t| {
            t.value
                .chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
        })
    };
    x.emails.is_empty()
        && x.name.trim().to_lowercase() == c.name.trim().to_lowercase()
        && digits(x) == digits(c)
}

fn path(state: &AppState) -> PathBuf {
    state.store.config_file(CONTACTS)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn changed(app: &AppHandle) {
    let _ = app.emit("contacts-changed", ());
}

/// What the window gets: everything but the cards' server copies.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactsView {
    pub books: Vec<AddressBook>,
    pub people: Vec<Person>,
}

fn view(b: &Book) -> ContactsView {
    let mut people: Vec<Person> = b
        .people
        .iter()
        .map(|p| Person {
            vcard: String::new(),
            ..p.clone()
        })
        .collect();
    people.sort_by_key(|p| p.name.to_lowercase());
    ContactsView {
        books: b.books.clone(),
        people,
    }
}

#[tauri::command]
pub fn contacts_list(state: State<'_, AppState>) -> ContactsView {
    state.contacts.read(&path(&state), view)
}

/// Tidy a person from the window; None when nothing is left in it.
fn tidy(mut p: Person) -> Option<Person> {
    let clean = |v: Vec<Labeled>| -> Vec<Labeled> {
        v.into_iter()
            .map(|l| Labeled {
                value: l.value.trim().to_string(),
                label: l.label,
            })
            .filter(|l| !l.value.is_empty())
            .collect()
    };
    p.emails = clean(p.emails);
    p.phones = clean(p.phones);
    for s in [
        &mut p.name,
        &mut p.first,
        &mut p.last,
        &mut p.org,
        &mut p.title,
        &mut p.birthday,
        &mut p.url,
    ] {
        *s = s.trim().to_string();
    }
    p.address = p.address.trim().to_string();
    p.note = p.note.trim().to_string();
    if p.name.is_empty() {
        p.name = [p.first.as_str(), p.last.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
    if p.name.is_empty() {
        p.name = p.org.clone();
    }
    if p.name.is_empty() {
        p.name = p
            .emails
            .first()
            .map(|e| e.value.clone())
            .unwrap_or_default();
    }
    if p.name.is_empty() && p.phones.is_empty() {
        return None;
    }
    Some(p)
}

/// Add someone, or save the changes to them.
#[tauri::command]
pub fn contact_save(
    app: AppHandle,
    state: State<'_, AppState>,
    person: Person,
) -> CmdResult<Person> {
    let mut p = tidy(person).ok_or("empty")?;
    if p.book.is_empty() {
        p.book = LOCAL.into();
    }
    let saved = state
        .contacts
        .change(&path(&state), |b| -> Result<Person, String> {
            if p.book != LOCAL {
                let bk = b
                    .books
                    .iter()
                    .find(|x| x.id == p.book)
                    .ok_or("no such address book")?;
                if bk.read_only {
                    return Err("read-only".into());
                }
            }
            p.updated = now();
            match b
                .people
                .iter()
                .position(|x| x.id == p.id && !p.id.is_empty())
            {
                Some(i) => {
                    let old = b.people[i].clone();
                    if old.book != p.book {
                        // Moved to another address book: gone from the old one.
                        if !old.href.is_empty() {
                            b.gone.push(Gone {
                                book: old.book.clone(),
                                href: old.href.clone(),
                                etag: old.etag.clone(),
                            });
                        }
                        p.href.clear();
                        p.etag.clear();
                    } else {
                        p.href = old.href;
                        p.etag = old.etag;
                    }
                    p.vcard = old.vcard;
                    p.uid = if old.uid.is_empty() {
                        p.id.clone()
                    } else {
                        old.uid
                    };
                    p.dirty = p.book != LOCAL;
                    b.people[i] = p.clone();
                }
                None => {
                    p.id = uuid::Uuid::new_v4().to_string();
                    p.uid = p.id.clone();
                    p.href.clear();
                    p.etag.clear();
                    p.vcard.clear();
                    p.dirty = p.book != LOCAL;
                    b.people.push(p.clone());
                }
            }
            Ok(p.clone())
        })
        .map_err(err)??;
    changed(&app);
    if saved.dirty {
        spawn_sync(&app, Some(saved.book.clone()));
    }
    Ok(Person {
        vcard: String::new(),
        ..saved
    })
}

#[tauri::command]
pub fn contacts_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CmdResult<()> {
    let books = state
        .contacts
        .change(&path(&state), |b| {
            let mut books = Vec::new();
            for p in b.people.iter().filter(|p| ids.contains(&p.id)) {
                if p.book != LOCAL && !p.href.is_empty() {
                    b.gone.push(Gone {
                        book: p.book.clone(),
                        href: p.href.clone(),
                        etag: p.etag.clone(),
                    });
                    books.push(p.book.clone());
                }
            }
            b.people.retain(|p| !ids.contains(&p.id));
            books
        })
        .map_err(err)?;
    changed(&app);
    if !books.is_empty() {
        spawn_sync(&app, None);
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Imported {
    pub added: usize,
    pub updated: usize,
}

/// Cards from a .vcf file (picked here when `file` is None) into an address book.
#[tauri::command]
pub async fn contacts_import(
    app: AppHandle,
    state: State<'_, AppState>,
    file: Option<String>,
    book: String,
) -> CmdResult<Option<Imported>> {
    let file = match file {
        Some(f) => PathBuf::from(f),
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .add_filter("vCard", &["vcf", "vcard"])
                .pick_file(move |p| {
                    let _ = tx.send(p);
                });
            match rx.await.ok().flatten() {
                Some(p) => p.into_path().map_err(err)?,
                None => return Ok(None),
            }
        }
    };
    let bytes = tokio::fs::read(&file).await.map_err(err)?;
    let text = String::from_utf8_lossy(&bytes);
    let cards = vcard::parse_all(&text);
    if cards.is_empty() {
        return Err("no-cards".into());
    }
    let book = if book.is_empty() {
        LOCAL.to_string()
    } else {
        book
    };
    let result = state
        .contacts
        .change(&path(&state), |b| -> Result<Imported, String> {
            if book != LOCAL && !b.books.iter().any(|x| x.id == book && !x.read_only) {
                return Err("no such address book".into());
            }
            let (mut added, mut updated) = (0, 0);
            let t = now();
            for mut c in cards {
                c.book = book.clone();
                c.updated = t;
                c.dirty = book != LOCAL;
                let same = b
                    .people
                    .iter_mut()
                    .find(|x| x.book == book && same_person(x, &c));
                match same {
                    Some(x) => {
                        c.id = x.id.clone();
                        c.uid = x.uid.clone();
                        c.href = x.href.clone();
                        c.etag = x.etag.clone();
                        if !x.href.is_empty() {
                            c.vcard = x.vcard.clone();
                        }
                        *x = c;
                        updated += 1;
                    }
                    None => {
                        c.id = uuid::Uuid::new_v4().to_string();
                        if c.uid.is_empty() {
                            c.uid = c.id.clone();
                        }
                        if book != LOCAL {
                            c.vcard.clear();
                        }
                        b.people.push(c);
                        added += 1;
                    }
                }
            }
            Ok(Imported { added, updated })
        })
        .map_err(err)??;
    changed(&app);
    if book != LOCAL {
        spawn_sync(&app, Some(book));
    }
    Ok(Some(result))
}

/// These people (everyone when `ids` is None) into a .vcf file (asked for
/// here when `file` is None). The number written, None if no file was chosen.
#[tauri::command]
pub async fn contacts_export(
    app: AppHandle,
    state: State<'_, AppState>,
    file: Option<String>,
    ids: Option<Vec<String>>,
) -> CmdResult<Option<usize>> {
    let people: Vec<Person> = state.contacts.read(&path(&state), |b| {
        b.people
            .iter()
            .filter(|p| ids.as_ref().is_none_or(|ids| ids.contains(&p.id)))
            .cloned()
            .collect()
    });
    let file = match file {
        Some(f) => PathBuf::from(f),
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let name = match people.as_slice() {
                [one] => format!("{}.vcf", crate::commands::safe_file_name(&one.name)),
                _ => "contacts.vcf".to_string(),
            };
            let mut dialog = app
                .dialog()
                .file()
                .add_filter("vCard", &["vcf"])
                .set_file_name(name);
            if let Ok(dir) = app.path().document_dir() {
                dialog = dialog.set_directory(dir);
            }
            dialog.save_file(move |p| {
                let _ = tx.send(p);
            });
            match rx.await.ok().flatten() {
                Some(p) => p.into_path().map_err(err)?,
                None => return Ok(None),
            }
        }
    };
    let text: String = people.iter().map(vcard::write).collect();
    tokio::fs::write(&file, text).await.map_err(err)?;
    Ok(Some(people.len()))
}

// ---- CardDAV ---------------------------------------------------------------------

fn secret_key(id: &str) -> String {
    format!("carddav:{id}")
}

/// The address books on a server. With `account` and no password, that mail
/// account's password; with no address, a guess from its domain.
#[tauri::command]
pub async fn carddav_discover(
    state: State<'_, AppState>,
    url: String,
    user: String,
    password: String,
    account: Option<String>,
) -> CmdResult<Vec<Found>> {
    if let Some(login) = dav::google_login(&state, account.as_deref()) {
        let dav = dav::connect(&state, account.as_deref(), &login, "").map_err(err)?;
        return dav::discover_google(&dav, &login, Kind::Card)
            .await
            .map_err(|e| format!("{e:#}"));
    }
    let pass = match (&account, password.is_empty()) {
        (Some(a), true) => state.store.password(a).map_err(err)?,
        _ => password,
    };
    let url = match url.trim() {
        "" => dav::guess(&user, Kind::Card)
            .or_else(|| user.rsplit_once('@').map(|(_, d)| format!("https://{d}/")))
            .ok_or("no-url")?,
        u => u.to_string(),
    };
    let dav = Dav::new(user.trim(), &pass);
    dav::discover(&dav, &url, Kind::Card)
        .await
        .map_err(|e| format!("{e:#}"))
}

/// Add a CardDAV address book (found by `carddav_discover`) and sync it.
#[tauri::command]
pub fn carddav_add(
    app: AppHandle,
    state: State<'_, AppState>,
    book: AddressBook,
    password: String,
) -> CmdResult<AddressBook> {
    let mut book = book;
    book.id = uuid::Uuid::new_v4().to_string();
    book.url = book.url.trim().to_string();
    book.synced = None;
    book.error = None;
    if book.url.is_empty() {
        return Err("no-url".into());
    }
    let p = path(&state);
    let known = |b: &Book| {
        b.books
            .iter()
            .any(|x| x.url == book.url && x.user == book.user)
    };
    if state.contacts.read(&p, known) {
        return Err("already-added".into());
    }
    // The password first: a book is never there without it.
    if book.account.is_none() {
        state
            .store
            .set_secret(&secret_key(&book.id), &password)
            .map_err(err)?;
    }
    let added = state
        .contacts
        .change(&p, |b| {
            if known(b) {
                return Err("already-added".to_string());
            }
            b.books.push(book.clone());
            Ok(book.clone())
        })
        .map_err(err)?;
    let added = match added {
        Ok(a) => a,
        Err(e) => {
            let _ = state.store.set_secret(&secret_key(&book.id), "");
            return Err(e);
        }
    };
    changed(&app);
    spawn_sync(&app, Some(added.id.clone()));
    Ok(added)
}

/// Stop syncing an address book: its people are taken off this computer (they
/// stay on the server).
#[tauri::command]
pub fn carddav_remove(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state
        .contacts
        .change(&path(&state), |b| {
            b.books.retain(|x| x.id != id);
            b.people.retain(|p| p.book != id);
            b.gone.retain(|g| g.book != id);
        })
        .map_err(err)?;
    let _ = state.store.set_secret(&secret_key(&id), "");
    changed(&app);
    Ok(())
}

/// Sync one address book (every one when `id` is None) now.
#[tauri::command]
pub async fn contacts_sync(app: AppHandle, id: Option<String>) -> CmdResult<ContactsView> {
    sync(&app, id.as_deref()).await;
    let st = app.state::<AppState>();
    Ok(st.contacts.read(&path(&st), view))
}

fn spawn_sync(app: &AppHandle, id: Option<String>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { sync(&app, id.as_deref()).await });
}

/// Sync at start and then every so often.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            sync(&app, None).await;
            tokio::time::sleep(EVERY).await;
        }
    });
}

async fn sync(app: &AppHandle, id: Option<&str>) {
    let st = app.state::<AppState>();
    let p = path(&st);
    let ids: Vec<String> = st.contacts.read(&p, |b| {
        b.books
            .iter()
            .filter(|x| id.is_none_or(|id| x.id == id))
            .map(|x| x.id.clone())
            .collect()
    });
    for id in ids {
        let r = sync_book(app, &id).await;
        if let Err(e) = &r {
            log::warn!("contacts sync: {e:#}");
        }
    }
}

async fn sync_book(app: &AppHandle, id: &str) -> Result<()> {
    let st = app.state::<AppState>();
    let _one = st.contacts.syncing.lock().await;
    let p = path(&st);
    let Some(book) = st
        .contacts
        .read(&p, |b| b.books.iter().find(|x| x.id == id).cloned())
    else {
        return Ok(());
    };
    let result = match dav::connect(
        &st,
        book.account.as_deref(),
        &book.user,
        &secret_key(&book.id),
    ) {
        Ok(dav) => run_sync(&st, &p, &book, &dav).await,
        Err(e) => Err(e),
    };
    let read_only = matches!(&result, Ok(true));
    st.contacts.change(&p, |b| {
        if let Some(x) = b.books.iter_mut().find(|x| x.id == id) {
            x.synced = Some(now());
            x.error = result.as_ref().err().map(|e| format!("{e:#}"));
            x.read_only |= read_only;
        }
    })?;
    changed(app);
    result.map(|_| ())
}

/// One round: deletions and changes made here go up, then what changed on
/// the server comes down (the server's copy wins a conflict). True if the
/// server refused a change (the address book is read-only).
async fn run_sync(st: &AppState, path: &Path, book: &AddressBook, dav: &Dav) -> Result<bool> {
    let c = &st.contacts;
    let mut denied = false;
    // Deleted here.
    let gone: Vec<Gone> = c.read(path, |b| {
        b.gone
            .iter()
            .filter(|g| g.book == book.id)
            .cloned()
            .collect()
    });
    for g in gone {
        dav::delete(dav, &dav::join(&book.url, &g.href), &g.etag).await?;
        c.change(path, |b| {
            b.gone.retain(|x| !(x.book == g.book && x.href == g.href))
        })?;
    }
    // Changed here.
    let dirty: Vec<Person> = c.read(path, |b| {
        b.people
            .iter()
            .filter(|x| x.book == book.id && x.dirty)
            .cloned()
            .collect()
    });
    for p in dirty {
        let card = vcard::write(&p);
        let new = p.href.is_empty();
        // Google names a new contact itself.
        if new && dav.is_google() {
            let href = dav::post_card(dav, &book.url, &card).await?;
            c.change(path, |b| match &href {
                // Its etag and Google's text of it come with the fetch below.
                Some(h) => {
                    if let Some(x) = b.people.iter_mut().find(|x| x.id == p.id) {
                        x.href = h.clone();
                        x.etag.clear();
                        x.vcard = card.clone();
                        if x.updated == p.updated {
                            x.dirty = false;
                        }
                    }
                }
                // Where is not said: the listing below brings it back from the server.
                None => b.people.retain(|x| x.id != p.id),
            })?;
            continue;
        }
        let url = if new {
            dav::new_item_url(&book.url, &p.uid, "vcf")
        } else {
            dav::join(&book.url, &p.href)
        };
        let href = if new {
            dav::path_of(&url)
        } else {
            p.href.clone()
        };
        let res = dav::put(
            dav,
            &url,
            &card,
            if new { None } else { Some(&p.etag) },
            Kind::Card,
        )
        .await?;
        denied |= matches!(res, Put::Denied);
        c.change(path, |b| {
            let Some(x) = b.people.iter_mut().find(|x| x.id == p.id) else {
                return;
            };
            match &res {
                Put::Done(etag) => {
                    x.href = href.clone();
                    x.etag = etag.clone();
                    x.vcard = card.clone();
                    // Unless it was changed again meanwhile.
                    if x.updated == p.updated {
                        x.dirty = false;
                    }
                }
                // The server's copy is fetched below and replaces ours.
                Put::Conflict => {
                    x.href = href.clone();
                    x.etag.clear();
                    x.dirty = false;
                }
                Put::Denied => {
                    x.etag.clear();
                    x.dirty = false;
                }
            }
        })?;
        // A refused new card never reaches the server: it is dropped here too.
        if new && matches!(res, Put::Denied) {
            c.change(path, |b| b.people.retain(|x| x.id != p.id))?;
        }
    }
    // What the server has.
    let remote = dav::list(dav, &book.url, Kind::Card, None).await?;
    let local: Vec<(String, String, bool)> = c.read(path, |b| {
        b.people
            .iter()
            .filter(|x| x.book == book.id && !x.href.is_empty())
            .map(|x| (x.href.clone(), x.etag.clone(), x.dirty))
            .collect()
    });
    let (fetch, dropped) = dav::plan(&local, &remote);
    let cards = if fetch.is_empty() {
        vec![]
    } else {
        dav::fetch(dav, &book.url, Kind::Card, &fetch).await?
    };
    let t = now();
    c.change(path, |b| {
        let dropped: Vec<String> = dropped.iter().map(|h| dav::path_of(h)).collect();
        b.people.retain(|x| {
            !(x.book == book.id
                && !x.dirty
                && !x.href.is_empty()
                && dropped.contains(&dav::path_of(&x.href)))
        });
        for (href, etag, text) in cards {
            let Some(mut card) = vcard::parse_all(&text).into_iter().next() else {
                continue;
            };
            card.book = book.id.clone();
            card.href = href.clone();
            card.etag = etag;
            card.dirty = false;
            card.updated = t;
            let key = dav::path_of(&href);
            match b
                .people
                .iter_mut()
                .find(|x| x.book == book.id && !x.href.is_empty() && dav::path_of(&x.href) == key)
            {
                // Changed here meanwhile: goes up next time.
                Some(x) if x.dirty => {}
                Some(x) => {
                    card.id = x.id.clone();
                    if card.uid.is_empty() {
                        card.uid = x.uid.clone();
                    }
                    *x = card;
                }
                None => {
                    card.id = uuid::Uuid::new_v4().to_string();
                    if card.uid.is_empty() {
                        card.uid = card.id.clone();
                    }
                    b.people.push(card);
                }
            }
        }
    })?;
    Ok(denied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, email: &str) -> Person {
        Person {
            id: name.into(),
            name: name.into(),
            emails: vec![Labeled {
                value: email.into(),
                label: String::new(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn keeps_and_finds_people() {
        let dir = std::env::temp_dir().join(format!("vistivka-contacts-{}", uuid::Uuid::new_v4()));
        let file = dir.join("contacts.json");
        let c = Contacts::default();
        c.change(&file, |b| {
            b.people.push(person("Olena Koval", "olena@example.com"));
            b.people.push(person("Petro", "boss@koval.example"));
            b.people.push(person("Ivan", "ivan@example.com"));
        })
        .unwrap();
        // Another instance (another computer) sees it.
        let other = Contacts::default();
        assert_eq!(other.read(&file, |b| b.people.len()), 3);
        let hits = c.search(&file, "kov", 5);
        assert_eq!(hits[0].name, "Olena Koval", "a name before an address");
        assert_eq!(hits[1].address, "boss@koval.example");
        assert!(c.search(&file, "nobody", 5).is_empty());
        // A half-synced file is not written over.
        fs::write(&file, b"{ broken").unwrap();
        assert!(c.change(&file, |b| b.people.clear()).is_err());
        assert_eq!(
            c.read(&file, |b| b.people.len()),
            3,
            "the last good copy is kept"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn imported_cards_find_their_person() {
        let mut a = person("Марія Петренко", "");
        a.emails.clear();
        a.uid = "local-uuid".into();
        a.phones = vec![Labeled {
            value: "+380 44 111-22-33".into(),
            label: "home".into(),
        }];
        let mut again = a.clone();
        again.uid.clear();
        again.phones[0].value = "+380441112233".into();
        assert!(
            same_person(&a, &again),
            "no UID, no address: name and phone"
        );
        again.phones[0].value = "+380440000000".into();
        assert!(!same_person(&a, &again), "another number: someone else");
        let b = person("Olena", "Olena@Example.com");
        let mut c = person("O. K.", "olena@example.com ");
        c.uid = "other".into();
        assert!(same_person(&b, &c), "the same first address");
    }

    #[test]
    fn tidies_input() {
        let p = Person {
            first: " Olena ".into(),
            last: "Koval".into(),
            emails: vec![
                Labeled {
                    value: " ".into(),
                    label: "work".into(),
                },
                Labeled {
                    value: " o@k.example ".into(),
                    label: String::new(),
                },
            ],
            ..Default::default()
        };
        let t = tidy(p).unwrap();
        assert_eq!(t.name, "Olena Koval");
        assert_eq!(t.emails.len(), 1);
        assert_eq!(t.emails[0].value, "o@k.example");
        assert!(tidy(Person::default()).is_none());
    }
}
