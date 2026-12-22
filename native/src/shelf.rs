//! Bookmarks and history, kept in plain text files with one page per line.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The oldest visits make room for new ones.
const MOST_VISITS: usize = 5000;
/// How the icon of a bookmark starts. The whole picture is in its address, so showing it
/// never opens a file.
pub const ICON: &str = "data:image/png;base64,";

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
}

impl Entry {
    pub fn name(&self) -> &str {
        match self.title.trim() {
            "" => &self.url,
            title => title,
        }
    }
}

pub struct Shelves {
    bookmarks: Mutex<Shelf>,
    /// They have a file of their own, because older versions would show them as a part of
    /// the title. Locked after the bookmarks, never before.
    icons: Mutex<Shelf>,
    history: Mutex<Shelf>,
}

impl Shelves {
    /// Without a folder, everything is forgotten when Crust closes.
    pub fn open(folder: Option<&Path>) -> Self {
        let shelf = |name| Shelf::open(folder.map(|folder| folder.join(name)));
        let bookmarks = shelf("Bookmarks.txt");
        let mut icons = shelf("Bookmark icons.txt");
        icons
            .entries
            .retain(|icon| icon.title.starts_with(ICON) && bookmarks.has(&icon.url));
        Self {
            bookmarks: Mutex::new(bookmarks),
            icons: Mutex::new(icons),
            history: Mutex::new(shelf("History.txt")),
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
        lock(&self.bookmarks).has(url)
    }

    /// Adds a bookmark, or removes it if it's already there.
    pub fn toggle_bookmark(&self, url: &str, title: &str) {
        if !self.remove_bookmark(url) {
            let mut bookmarks = lock(&self.bookmarks);
            bookmarks.entries.push(entry(url, title));
            bookmarks.save();
        }
    }

    /// Returns whether it was there.
    pub fn remove_bookmark(&self, url: &str) -> bool {
        let mut bookmarks = lock(&self.bookmarks);
        if !bookmarks.remove(url) {
            return false;
        }
        bookmarks.save();
        let mut icons = lock(&self.icons);
        if icons.remove(url) {
            icons.save();
        }
        true
    }

    pub fn rename_bookmark(&self, url: &str, title: &str) {
        let mut bookmarks = lock(&self.bookmarks);
        let place = bookmarks.entries.iter().position(|old| old.url == url);
        if let Some(place) = place {
            bookmarks.entries[place] = entry(url, title);
            bookmarks.save();
        }
    }

    pub fn bookmark_icon(&self, url: &str) -> Option<String> {
        let icons = lock(&self.icons);
        let icon = icons.entries.iter().find(|icon| icon.url == url)?;
        Some(icon.title.clone())
    }

    /// Returns whether it's a new one.
    pub fn set_bookmark_icon(&self, url: &str, icon: &str) -> bool {
        let bookmarks = lock(&self.bookmarks);
        let mut icons = lock(&self.icons);
        let new = entry(url, icon);
        if !icon.starts_with(ICON) || !bookmarks.has(url) || icons.entries.contains(&new) {
            return false;
        }
        icons.remove(url);
        icons.entries.push(new);
        icons.save();
        true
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

    fn has(&self, url: &str) -> bool {
        self.entries.iter().any(|entry| entry.url == url)
    }

    /// Returns whether it was there.
    fn remove(&mut self, url: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.url != url);
        self.entries.len() < before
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

    fn new_folder(name: &str) -> PathBuf {
        let name = format!("crust-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn remembers_pages_after_a_restart() {
        let folder = new_folder("shelf");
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

    #[test]
    fn icons_stay_with_their_bookmarks() {
        let folder = new_folder("icons");
        let (list, icons) = (
            folder.join("Bookmarks.txt"),
            folder.join("Bookmark icons.txt"),
        );
        let (a, b) = ("https://a.test/", "https://b.test/");
        // From a version that had no icons
        fs::write(&list, format!("{a}\tA\n{b}\tB\n")).unwrap();
        let shelves = Shelves::open(Some(&folder));
        assert_eq!(shelves.bookmarks(), [entry(a, "A"), entry(b, "B")]);
        assert_eq!(shelves.bookmark_icon(a), None);

        let icon = format!("{ICON}AAAA");
        assert!(shelves.set_bookmark_icon(a, &icon));
        assert!(!shelves.set_bookmark_icon(a, &icon));
        assert!(!shelves.set_bookmark_icon(b, "file:///C:/b.png"));
        assert!(!shelves.set_bookmark_icon("https://c.test/", &icon));
        shelves.rename_bookmark(a, "Another\tname");

        let shelves = Shelves::open(Some(&folder));
        assert_eq!(shelves.bookmark_icon(a), Some(icon));
        // Older versions still have to understand this one.
        let text = fs::read_to_string(&list).unwrap();
        assert_eq!(text, format!("{a}\tAnother name\n{b}\tB\n"));

        shelves.toggle_bookmark(a, "");
        shelves.toggle_bookmark(a, "A");
        assert_eq!(shelves.bookmark_icon(a), None);

        fs::write(&icons, format!("{b}\tfile:///C:/b.png\n")).unwrap();
        assert_eq!(Shelves::open(Some(&folder)).bookmark_icon(b), None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
