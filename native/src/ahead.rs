//! Reads the scripts that a page needed last time while its site is still answering.
//!
//! On a large page, scripts wait for each other: one of them asks for the next when it runs. If
//! the same scripts are kept from before, they can all be read at once, before anyone asks.

use crate::cache::Reader;
use crate::net::{Code, Net};
use blitz_traits::net::{Request, Url};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::collections::btree_map::{BTreeMap, Entry};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use std::{fs, mem};

/// Smaller scripts take less than a few milliseconds.
const WORTH_IT: usize = 64 << 10;
/// Sites load different scripts over time. Those that weren't there for this many visits go.
const VISITS: u32 = 3;
/// Scripts per kind of page, and kinds of pages.
const MOST_SCRIPTS: usize = 24;
const MOST_PAGES: usize = 200;
/// A page that hasn't asked for a script by then won't.
const WAIT: Duration = Duration::from_secs(20);
const FILE: &str = "ahead.json";

/// The scripts that pages needed.
#[derive(Default)]
pub struct Ahead {
    pages: OnceLock<Mutex<Pages>>,
    changed: AtomicBool,
}

#[derive(Default, Serialize, Deserialize)]
struct Pages {
    /// Goes up with every visit.
    count: u32,
    known: HashMap<String, Needs>,
}

#[derive(Default, Serialize, Deserialize)]
struct Needs {
    /// When a page of this kind was last opened.
    opened: u32,
    visits: u32,
    scripts: Vec<Needed>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Needed {
    url: Url,
    /// Whether it was loaded with cookies.
    known: bool,
    /// The visit it was last needed in.
    seen: u32,
}

impl Ahead {
    /// Notes that a page needed a script.
    pub fn needed(&self, net: &Net, page: &Url, url: &Url, known: bool, length: usize) {
        if length < WORTH_IT || net.cache.folder().is_none() {
            return;
        }
        let mut pages = self.pages(net);
        let needs = pages.known.entry(kind_of(page)).or_default();
        let seen = needs.visits;
        if let Some(script) = needs.scripts.iter_mut().find(|it| it.url == *url) {
            (script.seen, script.known) = (seen, known);
        } else if needs.scripts.len() < MOST_SCRIPTS {
            let url = url.clone();
            needs.scripts.push(Needed { url, known, seen });
        } else {
            return;
        }
        self.changed.store(true, Ordering::Relaxed);
    }

    /// The scripts that a page like this one needed before. Counts as a visit.
    fn open(&self, net: &Net, page: &Url) -> Vec<Needed> {
        let mut pages = self.pages(net);
        pages.count = pages.count.wrapping_add(1);
        let count = pages.count;
        let Some(needs) = pages.known.get_mut(&kind_of(page)) else {
            return Vec::new();
        };
        needs.opened = count;
        needs.visits = needs.visits.wrapping_add(1);
        let visits = needs.visits;
        let recent = |script: &Needed| visits.wrapping_sub(script.seen) <= VISITS;
        needs.scripts.retain(recent);
        needs.scripts.clone()
    }

    pub fn save(&self, folder: Option<&Path>) {
        let (Some(folder), Some(pages)) = (folder, self.pages.get()) else {
            return;
        };
        if !self.changed.swap(false, Ordering::Relaxed) {
            return;
        }
        let mut pages = lock(pages);
        if pages.known.len() > MOST_PAGES {
            let mut opened: Vec<u32> = pages.known.values().map(|it| it.opened).collect();
            opened.sort_unstable();
            let oldest = opened[opened.len() - MOST_PAGES];
            pages.known.retain(|_, needs| needs.opened >= oldest);
        }
        let text = serde_json::to_vec(&*pages).unwrap_or_default();
        drop(pages);
        let new = folder.join("ahead.new");
        if fs::write(&new, text).is_ok() {
            let _ = fs::rename(new, folder.join(FILE));
        }
    }

    pub fn clear(&self) {
        if let Some(pages) = self.pages.get() {
            lock(pages).known.clear();
        }
    }

    fn pages(&self, net: &Net) -> MutexGuard<'_, Pages> {
        let pages = self.pages.get_or_init(|| {
            let folder = net.cache.folder();
            let text = folder.and_then(|folder| fs::read(folder.join(FILE)).ok());
            let pages = text.and_then(|text| serde_json::from_slice(&text).ok());
            Mutex::new(pages.unwrap_or_default())
        });
        lock(pages)
    }
}

impl Net {
    /// Starts reading what `page` will most likely need.
    pub fn read_ahead(self: &Arc<Self>, page: &Url) {
        if self.cache.folder().is_none() {
            return;
        }
        let (net, page) = (Arc::clone(self), page.clone());
        self.start(async move {
            for Needed { url, known, .. } in net.ahead.open(&net, &page) {
                let reader = Reader::new(&page, known);
                let request = Request::get(url);
                let Some(reply) = net.kept(&request, &reader).await else {
                    continue;
                };
                let text = Arc::new(reply.text());
                let sum = sum(&text);
                match lock(&EARLY).entry(sum) {
                    Entry::Vacant(place) => {
                        place.insert((Arc::clone(&text), Early::Reading(None)));
                    }
                    // Another tab has it read already.
                    Entry::Occupied(_) => continue,
                }
                Code::read_now(text, move |code| arrive(sum, code));
                net.start(async move {
                    tokio::time::sleep(WAIT).await;
                    let late = lock(&EARLY).remove(&sum);
                    if let Some((text, Early::Reading(Some(done)))) = late {
                        done(Code::Text(text.to_string()));
                    }
                });
            }
        });
    }
}

type Done = Box<dyn FnOnce(Code) + Send>;

/// A script that nobody has asked for yet, or that someone waits for.
enum Early {
    Reading(Option<Done>),
    Here(Code),
}

type Sum = (usize, u32);

static EARLY: Mutex<BTreeMap<Sum, (Arc<String>, Early)>> = Mutex::new(BTreeMap::new());

fn sum(text: &str) -> Sum {
    (text.len(), crc32fast::hash(text.as_bytes()))
}

/// A script was read. It goes to whoever waits for it.
fn arrive(sum: Sum, code: Code) {
    let mut early = lock(&EARLY);
    let Some((_, state)) = early.get_mut(&sum) else {
        return;
    };
    match mem::replace(state, Early::Reading(None)) {
        Early::Reading(Some(done)) => {
            early.remove(&sum);
            drop(early);
            done(code);
        }
        _ => *state = Early::Here(code),
    }
}

/// Gives a script to `done` if it was read early, now or when that's done. Otherwise it gives
/// `done` back.
pub fn claim(text: &str, done: Done) -> Option<Done> {
    let mut early = lock(&EARLY);
    if early.is_empty() {
        return Some(done);
    }
    let sum = sum(text);
    let Some((same, state)) = early.get_mut(&sum) else {
        return Some(done);
    };
    // A site could make up another script with this sum.
    if **same != *text {
        return Some(done);
    }
    match state {
        Early::Reading(Some(_)) => Some(done),
        Early::Reading(nobody) => {
            *nobody = Some(done);
            None
        }
        Early::Here(_) => {
            let here = early.remove(&sum);
            drop(early);
            if let Some((_, Early::Here(code))) = here {
                done(code);
            }
            None
        }
    }
}

/// Pages of a site that start the same usually need the same.
fn kind_of(page: &Url) -> String {
    let part = page.path().split('/').nth(1).unwrap_or_default();
    format!("{}/{part}", page.origin().ascii_serialization())
}

fn lock<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}
