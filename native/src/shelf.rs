//! Bookmarks and history, kept in plain text files with one page per line.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The oldest visits make room for new ones.
const MOST_VISITS: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
}

pub struct Shelves {
    bookmarks: Mutex<Shelf>,
    history: Mutex<Shelf>,
}

impl Shelves {
    /// Without a folder, everything is forgotten when Crust closes.
    pub fn open(folder: Option<&Path>) -> Self {
        let shelf = |name| Mutex::new(Shelf::open(folder.map(|folder| folder.join(name))));
        Self {
            bookmarks: shelf("Bookmarks.txt"),
            history: shelf("History.txt"),
        }
    }

    pub fn visit(&self, url: &str, title: &str) {
        let mut history = lock(&self.history);
        if history.entries.last().is_some_and(|last| last.url == url) {
            return;
        }
        history.entries.push(entry(url, title));
        let extra = history.entries.len().saturating_sub(MOST_VISITS);
        history.entries.drain(..extra);
        history.save();
    }

    /// The newest visits first.
    pub fn visits(&self) -> Vec<Entry> {
        lock(&self.history).entries.iter().rev().cloned().collect()
    }

    pub fn forget_visits(&self) {
        let mut history = lock(&self.history);
        history.entries.clear();
        history.save();
    }

    pub fn bookmarks(&self) -> Vec<Entry> {
        lock(&self.bookmarks).entries.clone()
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        let bookmarks = lock(&self.bookmarks);
        bookmarks.entries.iter().any(|entry| entry.url == url)
    }

    /// Adds a bookmark, or removes it if it's already there.
    pub fn toggle_bookmark(&self, url: &str, title: &str) {
        let mut bookmarks = lock(&self.bookmarks);
        let before = bookmarks.entries.len();
        bookmarks.entries.retain(|entry| entry.url != url);
        if bookmarks.entries.len() == before {
            bookmarks.entries.push(entry(url, title));
        }
        bookmarks.save();
    }
}

struct Shelf {
    file: Option<PathBuf>,
    entries: Vec<Entry>,
}

impl Shelf {
    fn open(file: Option<PathBuf>) -> Self {
        let text = file.as_ref().and_then(|file| fs::read_to_string(file).ok());
        let lines = text.as_deref().unwrap_or_default().lines();
        let entries = lines.filter_map(|line| line.split_once('\t'));
        let entries = entries.map(|(url, title)| entry(url, title)).collect();
        Self { file, entries }
    }

    /// Written beside the old file first, so a crash can't leave half a file.
    fn save(&self) {
        let Some(file) = &self.file else { return };
        let lines = self.entries.iter();
        let text: String = lines
            .map(|entry| format!("{}\t{}\n", entry.url, entry.title))
            .collect();
        let new = file.with_extension("new");
        if let Err(error) = fs::write(&new, text).and_then(|()| fs::rename(&new, file)) {
            eprintln!("Crust couldn't save {}: {error}", file.display());
        }
    }
}

fn entry(url: &str, title: &str) -> Entry {
    let clean = |text: &str| text.replace(char::is_control, " ");
    let (url, title) = (clean(url), clean(title));
    Entry { url, title }
}

fn lock(shelf: &Mutex<Shelf>) -> MutexGuard<'_, Shelf> {
    shelf.lock().expect("no panics while held")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_pages_after_a_restart() {
        let folder = std::env::temp_dir().join(format!("crust-shelf-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let shelves = Shelves::open(Some(&folder));
        shelves.visit("https://a.test/", "A\tpage\nwith a long name");
        shelves.visit("https://a.test/", "A again");
        shelves.visit("https://b.test/", "B");
        shelves.toggle_bookmark("https://b.test/", "B");

        let shelves = Shelves::open(Some(&folder));
        let visits = shelves.visits();
        assert_eq!(visits.len(), 2);
        assert_eq!(visits[0], entry("https://b.test/", "B"));
        assert_eq!(visits[1].title, "A page with a long name");
        assert!(shelves.is_bookmarked("https://b.test/"));
        shelves.toggle_bookmark("https://b.test/", "B");
        shelves.forget_visits();

        let shelves = Shelves::open(Some(&folder));
        assert!(shelves.visits().is_empty() && shelves.bookmarks().is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }
}
