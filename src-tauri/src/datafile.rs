//! A JSON file of the data folder's settings part kept in memory: read again
//! when another computer changed it (a synced folder), never written over
//! while it cannot be read (half-synced).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::store::{self, Stamp};

struct Loaded<T> {
    value: T,
    path: PathBuf,
    stamp: Stamp,
    bad: bool,
}

pub struct DataFile<T> {
    slot: Mutex<Option<Loaded<T>>>,
}

impl<T> Default for DataFile<T> {
    fn default() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }
}

impl<T: Default + Clone + Serialize + DeserializeOwned> DataFile<T> {
    fn load<'a>(slot: &'a mut Option<Loaded<T>>, path: &Path) -> &'a mut Loaded<T> {
        let st = store::stamp(path);
        let fresh = matches!(slot, Some(l) if l.path == path && l.stamp == st && !l.bad);
        if !fresh {
            let (value, bad) = match fs::read(path) {
                Err(_) => (T::default(), false),
                Ok(b) => match serde_json::from_slice::<T>(&b) {
                    Ok(v) => (v, false),
                    // Keep what we had; try again next time.
                    Err(_) => (
                        slot.as_ref()
                            .filter(|l| l.path == path)
                            .map(|l| l.value.clone())
                            .unwrap_or_default(),
                        true,
                    ),
                },
            };
            *slot = Some(Loaded {
                value,
                path: path.to_path_buf(),
                stamp: st,
                bad,
            });
        }
        slot.as_mut().unwrap()
    }

    pub fn read<R>(&self, path: &Path, f: impl FnOnce(&T) -> R) -> R {
        let mut g = self.slot.lock().unwrap();
        f(&Self::load(&mut g, path).value)
    }

    /// Change and write the file (all or nothing).
    pub fn change<R>(&self, path: &Path, f: impl FnOnce(&mut T) -> R) -> Result<R> {
        let mut g = self.slot.lock().unwrap();
        let l = Self::load(&mut g, path);
        if l.bad {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            return Err(anyhow!(
                "{name} in the data folder cannot be read right now"
            ));
        }
        let mut value = l.value.clone();
        let out = f(&mut value);
        store::write_json(path, &value)?;
        l.value = value;
        l.stamp = store::stamp(path);
        Ok(out)
    }
}
