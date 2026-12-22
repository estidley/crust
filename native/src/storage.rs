//! What sites save with `localStorage`. It stays for the next start, in one file per site,
//! encrypted with the Windows account. Windows opened as incognito save nothing.

use crate::settings::sealed;
use graviola::hashing::{Hash, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

const NOTHING: &str = "{}";

#[derive(Default)]
pub struct Storage {
    folder: Option<PathBuf>,
    sites: Mutex<Sites>,
}

#[derive(Default)]
struct Sites {
    known: HashMap<String, Saved>,
    /// How often everything was cleared.
    cleared: usize,
}

struct Saved {
    /// Everything of one site, as JSON.
    items: String,
    changed: bool,
}

impl Storage {
    /// Keeps things in a folder inside `folder`.
    pub fn open(folder: Option<&Path>) -> Self {
        Self {
            folder: folder.map(|folder| folder.join("Local Storage")),
            sites: Mutex::default(),
        }
    }

    fn sites(&self) -> MutexGuard<'_, Sites> {
        self.sites.lock().expect("no panics while held")
    }

    fn file(&self, site: &str) -> Option<PathBuf> {
        let mut name = String::new();
        for byte in Sha256::hash(site.as_bytes()).as_ref() {
            let _ = write!(name, "{byte:02x}");
        }
        Some(self.folder.as_ref()?.join(name))
    }

    /// What a site has saved, and a number to save more with.
    pub fn saved_by(&self, site: &str) -> (String, usize) {
        let mut sites = self.sites();
        let cleared = sites.cleared;
        if let Some(saved) = sites.known.get(site) {
            return (saved.items.clone(), cleared);
        }
        let read = || {
            let text = sealed::turn(&fs::read(self.file(site)?).ok()?, false)?;
            String::from_utf8(text).ok()
        };
        let items = read().unwrap_or_else(|| NOTHING.to_owned());
        let saved = Saved {
            items: items.clone(),
            changed: false,
        };
        sites.known.insert(site.to_owned(), saved);
        (items, cleared)
    }

    /// Pages that were open when everything was cleared still have the old things, so they can't
    /// save any more until they load again.
    pub fn save_for(&self, site: &str, items: String, since: usize) {
        let mut sites = self.sites();
        if sites.cleared == since {
            let changed = true;
            sites
                .known
                .insert(site.to_owned(), Saved { items, changed });
        }
    }

    /// Writes down what changed.
    pub fn save(&self) {
        let Some(folder) = &self.folder else {
            return;
        };
        // Held until the end, so that nothing comes back that is cleared meanwhile.
        let mut sites = self.sites();
        for (site, saved) in &mut sites.known {
            if !saved.changed {
                continue;
            }
            let Some(file) = self.file(site) else {
                continue;
            };
            let written = if saved.items == NOTHING {
                fs::remove_file(&file).is_ok() || !file.exists()
            } else {
                let _ = fs::create_dir_all(folder);
                write(&file, saved.items.as_bytes())
            };
            saved.changed = !written;
        }
    }

    pub fn clear(&self) {
        let mut sites = self.sites();
        sites.known.clear();
        sites.cleared += 1;
        if let Some(folder) = &self.folder {
            // It isn't there before the first site saves something.
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// Replaces an encrypted file. A crash can't leave half of one.
pub fn write(file: &Path, text: &[u8]) -> bool {
    let next = file.with_extension("new");
    sealed::turn(text, true)
        .is_some_and(|sealed| fs::write(&next, sealed).is_ok() && fs::rename(&next, file).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_stays_until_cleared() {
        let folder = std::env::temp_dir().join(format!("crust-storage-{}", std::process::id()));
        let (site, items) = ("https://example.com", r#"{"a":"secret"}"#);
        let storage = Storage::open(Some(&folder));
        let (nothing, since) = storage.saved_by(site);
        assert_eq!(nothing, NOTHING);
        storage.save_for(site, items.to_owned(), since);
        storage.save();
        let raw = fs::read(storage.file(site).unwrap()).unwrap();
        assert!(!raw.windows(6).any(|part| part == b"secret"));

        let storage = Storage::open(Some(&folder));
        let (saved, since) = storage.saved_by(site);
        assert_eq!(saved, items);
        assert_eq!(storage.saved_by("https://other.example").0, NOTHING);
        storage.clear();
        // From a page that was already open.
        storage.save_for(site, items.to_owned(), since);
        storage.save();
        assert_eq!(storage.saved_by(site).0, NOTHING);
        assert_eq!(Storage::open(Some(&folder)).saved_by(site).0, NOTHING);
        let _ = fs::remove_dir_all(&folder);
    }
}
