//! What the address bar offers while somebody types: pages they know. Nothing they type leaves
//! this computer before they press Enter.

use crate::address;
use crate::settings::SearchSettings;
use crate::shelf::{Entry, Shelves};
use blitz_traits::net::Url;
use std::collections::HashMap;

const MOST: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Search,
    Page,
    Bookmark,
}

#[derive(Clone, PartialEq)]
pub struct Hint {
    pub kind: Kind,
    pub text: String,
    /// The address, if `text` is something else.
    pub note: String,
    pub url: Url,
}

/// The first one is what Enter does.
pub fn hints(typed: &str, shelves: &Shelves, search: &SearchSettings) -> Vec<Hint> {
    pick(typed, &shelves.bookmarks(), &shelves.visits(), search)
}

fn pick(typed: &str, bookmarks: &[Entry], visits: &[Entry], search: &SearchSettings) -> Vec<Hint> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let url = address::read_with_search(typed, search);
    let is_search = Url::parse(&search.search_url_for(typed.trim())).is_ok_and(|it| it == url);
    let mut hints = vec![Hint {
        kind: if is_search { Kind::Search } else { Kind::Page },
        text: typed.trim().to_owned(),
        note: if is_search { "Search the web" } else { "" }.to_owned(),
        url,
    }];
    // How well each page fits, how often people were there, and when they were there last.
    let mut pages: HashMap<&str, (u8, usize, usize, Hint)> = HashMap::new();
    let bookmarks = bookmarks.iter().map(|entry| (Kind::Bookmark, entry));
    let visits = visits.iter().map(|entry| (Kind::Page, entry));
    for (at, (kind, entry)) in bookmarks.chain(visits).enumerate() {
        if let Some((_, times, ..)) = pages.get_mut(entry.url.as_str()) {
            *times += 1;
            continue;
        }
        let Some((fit, url)) = fit(entry, &words).zip(Url::parse(&entry.url).ok()) else {
            continue;
        };
        let hint = Hint {
            kind,
            text: entry.name().to_owned(),
            note: bare(&entry.url).to_owned(),
            url,
        };
        pages.insert(&entry.url, (fit, 1, at, hint));
    }
    let mut pages: Vec<_> = pages.into_values().collect();
    pages.sort_by_key(|(fit, times, at, _)| (*fit, usize::MAX - times, *at));
    let first = hints[0].url.clone();
    let pages = pages.into_iter().map(|(.., hint)| hint);
    hints.extend(pages.filter(|hint| hint.url != first).take(MOST));
    hints
}

/// How well a page fits, from 0 for the best. Nothing if it doesn't have all words.
fn fit(entry: &Entry, words: &[String]) -> Option<u8> {
    let title = entry.name().to_lowercase();
    let place = bare(&entry.url).to_lowercase();
    if !words
        .iter()
        .all(|word| title.contains(word) || place.contains(word))
    {
        return None;
    }
    let first = &words[0];
    let mut parts = title.split(|letter: char| !letter.is_alphanumeric());
    Some(if place.starts_with(first) {
        0
    } else if parts.any(|part| part.starts_with(first)) {
        1
    } else {
        2
    })
}

/// An address without what's the same for most of them.
fn bare(url: &str) -> &str {
    let bare = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let bare = bare.unwrap_or(url);
    let bare = bare.strip_prefix("www.").unwrap_or(bare);
    bare.strip_suffix('/').unwrap_or(bare)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, title: &str) -> Entry {
        Entry {
            url: url.to_owned(),
            title: title.to_owned(),
        }
    }

    #[test]
    fn known_pages_come_after_what_enter_does() {
        let bookmarks = [entry("https://www.youtube.com/", "YouTube")];
        let visits = [
            entry("https://a.test/", "All about youth"),
            entry("https://news.test/you", "News"),
            entry("https://news.test/you", "News"),
            entry("https://b.test/", "Something else"),
        ];
        let search = SearchSettings::default();
        let hints = pick("you", &bookmarks, &visits, &search);
        let all: Vec<_> = hints.iter().map(|hint| (hint.kind, &*hint.text)).collect();
        let known = [
            (Kind::Search, "you"),
            (Kind::Bookmark, "YouTube"),
            (Kind::Page, "All about youth"),
            (Kind::Page, "News"),
        ];
        assert_eq!(all, known);
        assert_eq!(hints[1].note, "youtube.com");
        // An address isn't offered twice.
        let hints = pick("a.test", &bookmarks, &visits, &search);
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].kind, Kind::Page);
        assert!(pick("  ", &bookmarks, &visits, &search).is_empty());
    }
}
