//! Where the mail cache lives: in the data folder's `mail` subfolder, so it
//! travels with the folder (another drive, a reinstalled or another system).
//!
//! A folder synced between computers must not have its database used by two
//! of them at once. The computer using it names itself in `mail/owner.json`
//! and renews the note every minute; any other computer meanwhile keeps a
//! cache of its own in its local folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::store::same_dir;

const DB: &str = "mail.db";
const SUB: &str = "mail";
const OWNER: &str = "owner.json";
/// This computer's own id, in its local folder.
const ID_FILE: &str = "computer-id";
/// An owner note older than this (seconds) was left by a computer that
/// stopped without removing it: crashed, switched off, asleep.
const STALE: u64 = 180;

#[derive(Serialize, Deserialize)]
struct Owner {
    id: String,
    computer: String,
    /// Unix seconds by the owner's clock.
    seen: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_owner(dir: &Path) -> Option<Owner> {
    serde_json::from_slice(&fs::read(dir.join(OWNER)).ok()?).ok()
}

pub struct MailHome {
    local: PathBuf,
    id: String,
    computer: String,
    /// The data folder's mail subfolder, while this computer uses it.
    held: Mutex<Option<PathBuf>>,
    /// The computer using the data folder's mail, when this one keeps its own.
    busy_by: Mutex<Option<String>>,
}

impl MailHome {
    pub fn new(local: &Path) -> Self {
        let id_path = local.join(ID_FILE);
        let id = match fs::read_to_string(&id_path).map(|s| s.trim().to_string()) {
            Ok(id) if !id.is_empty() => id,
            _ => {
                let id = uuid::Uuid::new_v4().to_string();
                let _ = fs::write(&id_path, &id);
                id
            }
        };
        let computer = hostname::get()
            .map(|h| h.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            local: local.to_path_buf(),
            id,
            computer,
            held: Mutex::new(None),
            busy_by: Mutex::new(None),
        }
    }

    /// This computer's own cache, used while the data folder's is busy.
    pub fn local_db(&self) -> PathBuf {
        self.local.join(DB)
    }

    /// Whether the cache in use is the data folder's, and if not, who has that one.
    pub fn state(&self) -> (bool, Option<String>) {
        (
            self.held.lock().unwrap().is_some(),
            self.busy_by.lock().unwrap().clone(),
        )
    }

    fn write_owner(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let note = Owner {
            id: self.id.clone(),
            computer: self.computer.clone(),
            seen: now(),
        };
        let tmp = dir.join("owner.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&note).unwrap_or_default())?;
        fs::rename(&tmp, dir.join(OWNER))
    }

    /// Claim the data folder's mail. `Err(Some(name))`: another computer uses
    /// it; `Err(None)`: the folder cannot be written.
    fn claim(&self, data: &Path) -> Result<PathBuf, Option<String>> {
        let dir = data.join(SUB);
        if let Some(o) = read_owner(&dir) {
            // A note from the future (clocks apart) counts as fresh.
            if o.id != self.id && now().saturating_sub(o.seen) < STALE {
                return Err(Some(if o.computer.is_empty() {
                    "?".into()
                } else {
                    o.computer
                }));
            }
        }
        self.write_owner(&dir).map_err(|_| None)?;
        Ok(dir)
    }

    fn release_dir(&self, dir: &Path) {
        if read_owner(dir).is_some_and(|o| o.id == self.id) {
            let _ = fs::remove_file(dir.join(OWNER));
        }
    }

    /// Stop using the data folder's mail: the app is quitting.
    pub fn release(&self) {
        if let Some(dir) = self.held.lock().unwrap().take() {
            self.release_dir(&dir);
        }
    }

    fn set(&self, held: Option<PathBuf>, busy_by: Option<String>) {
        *self.held.lock().unwrap() = held;
        *self.busy_by.lock().unwrap() = busy_by;
    }

    /// At start: the database to open for data folder `data`.
    pub fn place(&self, data: &Path) -> PathBuf {
        match self.claim(data) {
            Ok(dir) => {
                let target = dir.join(DB);
                self.set(Some(dir), None);
                target
            }
            Err(by) => {
                self.set(None, by);
                self.local_db()
            }
        }
    }

    /// The data folder's database could not be opened: keep a cache here.
    pub fn fall_back(&self) -> PathBuf {
        self.release();
        self.set(None, None);
        self.local_db()
    }

    /// Another data folder was chosen: use its mail from now on. With `carry`
    /// the cache in use moves into it (the folder is new to Vistivka).
    pub fn switch(&self, db: &Db, data: &Path, carry: bool) -> Result<()> {
        let old = self.held.lock().unwrap().clone();
        let (target, held, busy_by) = match self.claim(data) {
            Ok(dir) if old.as_ref().is_some_and(|o| same_dir(o, &dir)) => return Ok(()),
            Ok(dir) => (dir.join(DB), Some(dir), None),
            Err(by) => (self.local_db(), None, by),
        };
        if let Err(e) = db.relocate(&target, carry && held.is_some()) {
            if let Some(dir) = &held {
                self.release_dir(dir);
            }
            return Err(e);
        }
        if let Some(o) = &old {
            self.release_dir(o);
            // Empty once its mail moved along.
            let _ = fs::remove_dir(o);
        }
        self.set(held, busy_by);
        Ok(())
    }

    /// Renew the owner note. `Some(name)`: another computer took the data
    /// folder's mail over (this one slept past the deadline); the caller
    /// switches to the local cache with `lost`.
    pub fn beat(&self) -> Option<String> {
        let dir = self.held.lock().unwrap().clone()?;
        match read_owner(&dir) {
            Some(o) if o.id != self.id => Some(o.computer),
            _ => {
                let _ = self.write_owner(&dir);
                None
            }
        }
    }

    /// The data folder's mail was taken over by `by`: from now on the local cache.
    pub fn lost(&self, db: &Db, by: String) -> Result<()> {
        db.relocate(&self.local_db(), false)?;
        self.set(None, Some(by));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder_db(data: &Path) -> PathBuf {
        data.join(SUB).join(DB)
    }

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("vistivka-mailhome-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn one_computer_at_a_time() {
        let root = tmp("owner");
        let data = root.join("data");
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        let (a, b) = (
            MailHome::new(&root.join("a")),
            MailHome::new(&root.join("b")),
        );
        assert_ne!(a.id, b.id);
        assert_eq!(a.place(&data), folder_db(&data));
        // b finds the folder in use and keeps its own cache.
        assert_eq!(b.place(&data), b.local_db());
        assert_eq!(b.state(), (false, Some(a.computer.clone())));
        // a quits: the folder is free again.
        a.release();
        assert_eq!(b.place(&data), folder_db(&data));
        // A note left long ago does not keep the folder.
        let stale = Owner {
            id: "gone".into(),
            computer: "old".into(),
            seen: now() - STALE - 1,
        };
        fs::write(
            data.join(SUB).join(OWNER),
            serde_json::to_vec(&stale).unwrap(),
        )
        .unwrap();
        assert_eq!(a.place(&data), folder_db(&data));
        // b's renewal finds a there.
        *b.held.lock().unwrap() = Some(data.join(SUB));
        assert_eq!(b.beat(), Some(a.computer.clone()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_open_cache_moves_with_the_folder() {
        let root = tmp("move");
        let (data, local) = (root.join("data"), root.join("local"));
        fs::create_dir_all(&local).unwrap();
        let home = MailHome::new(&local);
        let path = home.place(&data);
        assert_eq!(path, folder_db(&data));
        let db = Db::open(&path).unwrap();
        let inbox = crate::db::FolderRow {
            path: "INBOX".into(),
            name: "INBOX".into(),
            role: Some("inbox".into()),
            selectable: true,
            depth: 0,
            sort: 0,
            unseen: None,
            total: None,
        };
        db.replace_folders("acc", &[inbox]).unwrap();
        // Another folder chosen: the open cache goes along.
        let other = root.join("other");
        home.switch(&db, &other, true).unwrap();
        assert!(same_dir(&db.file(), &folder_db(&other)));
        assert_eq!(db.account_ids().unwrap(), ["acc"]);
        assert!(!path.exists());
        assert!(read_owner(&data.join(SUB)).is_none());
        drop(db);
        let _ = fs::remove_dir_all(&root);
    }
}
