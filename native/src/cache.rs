//! Keeps what sites sent, so that it doesn't have to come again.
//!
//! Sites say how long an answer stays good and how to ask whether it has changed, as RFC 9111
//! describes. What one site's pages load is kept apart from what other sites' pages load:
//! otherwise sites could tell from it where you have been.

use crate::asks::{bytes, latin1};
use crate::net::Reply;
use blitz_traits::net::{Body, Bytes, Method, Request, Url};
use reqwest::StatusCode;
use reqwest::header::{
    AGE, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, DATE, ETAG, EXPIRES, HeaderMap, HeaderName,
    HeaderValue, IF_MATCH, IF_MODIFIED_SINCE, IF_NONE_MATCH, IF_RANGE, IF_UNMODIFIED_SINCE,
    LAST_MODIFIED, PRAGMA, RANGE, SET_COOKIE, VARY,
};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::task::spawn_blocking;

/// Longer answers aren't kept.
const LONGEST: usize = 48 << 20;
/// Above this many bytes, what wasn't used for longest goes.
const MOST: u64 = 320 << 20;
/// After this many new bytes it's time to look again.
const LOOK_AFTER: u64 = 32 << 20;
/// How exactly it's known when something was last used.
const USED_WITHIN: Duration = Duration::from_secs(3600);
/// A guess about how long something stays good isn't longer than a week.
const LONGEST_GUESS: u64 = 7 * 24 * 3600;
/// The lengths of the description and its checksum.
const START: usize = 8;

/// Requests that only look at something and don't say which part.
const ASKS_ITSELF: [HeaderName; 7] = [
    IF_MATCH,
    IF_MODIFIED_SINCE,
    IF_NONE_MATCH,
    IF_RANGE,
    IF_UNMODIFIED_SINCE,
    RANGE,
    AUTHORIZATION,
];

pub struct Cache {
    /// Without one, nothing is kept.
    folder: Option<PathBuf>,
    /// The sites that were loaded anew, and when.
    renewed: Mutex<HashMap<String, u64>>,
    /// Goes up when everything is forgotten.
    turn: AtomicUsize,
    written: AtomicU64,
}

/// For whom something is loaded.
#[derive(Clone, Debug)]
pub struct Reader {
    /// The site of the page.
    pub site: String,
    /// Whether the request goes out with cookies.
    pub known: bool,
    pub mode: Mode,
}

/// What a script wants from the cache, in `fetch`'s words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    Default,
    /// Leave it alone.
    NoStore,
    /// Get it from the site, and keep that.
    Reload,
    /// Ask the site each time.
    NoCache,
    /// However old it is.
    ForceCache,
    /// However old it is, and nothing if it isn't there.
    OnlyIfCached,
}

impl Reader {
    pub fn new(page: &Url, known: bool) -> Self {
        let site = page.origin().ascii_serialization();
        let mode = Mode::Default;
        Self { site, known, mode }
    }
}

/// A request that may be answered with something kept.
pub struct Wish {
    key: String,
    mode: Mode,
    site: String,
    url: Url,
    headers: HeaderMap,
    origin: Option<String>,
    cookies: Option<HeaderValue>,
    since: u64,
}

/// What is known about an answer.
#[derive(Clone, Serialize, Deserialize)]
struct About {
    key: String,
    headers: Vec<(String, String)>,
    /// What the request said that the answer depends on.
    depends: Vec<(String, Option<String>)>,
    /// When it came, in seconds since 1970.
    came: u64,
}

/// An answer from before.
pub struct Kept {
    about: About,
    headers: HeaderMap,
    body: Bytes,
}

/// An answer that is on its way and will be kept.
pub struct Saving {
    cache: Arc<Cache>,
    about: About,
    turn: usize,
    body: Vec<u8>,
    too_long: bool,
}

impl Cache {
    pub fn new(folder: Option<PathBuf>) -> Arc<Self> {
        if let Some(folder) = &folder {
            // Without it nothing is kept, and everything still works.
            let _ = fs::create_dir_all(folder);
        }
        Arc::new(Self {
            folder,
            renewed: Mutex::default(),
            turn: AtomicUsize::new(0),
            written: AtomicU64::new(LOOK_AFTER),
        })
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// What a request could be answered with, if it can be at all. `cookies` are those that go
    /// along with it.
    pub fn wish(
        &self,
        request: &Request,
        reader: &Reader,
        origin: Option<&str>,
        cookies: Option<HeaderValue>,
    ) -> Option<Wish> {
        self.folder.as_ref()?;
        let looks = reader.mode != Mode::NoStore
            && request.method == Method::GET
            && matches!(request.body, Body::Empty)
            && matches!(request.url.scheme(), "http" | "https")
            && !ASKS_ITSELF
                .iter()
                .any(|name| request.headers.contains_key(name))
            && !Rules::of(&request.headers).never;
        looks.then(|| Wish {
            key: key(&reader.site, reader.known, &request.url),
            mode: reader.mode,
            site: reader.site.clone(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            origin: origin.map(str::to_owned),
            cookies,
            since: now(),
        })
    }

    /// Finds what was kept for a request, however old it is.
    pub async fn find(self: &Arc<Self>, wish: &Wish) -> Option<Kept> {
        let path = self.path(&wish.key).filter(|_| wish.mode != Mode::Reload)?;
        let kept = spawn_blocking(move || read(&path)).await.ok()??;
        let same = |(name, value): &(String, Option<String>)| wish.said(name) == *value;
        let renewed = self.renewed().get(&wish.site).copied().unwrap_or_default();
        let fits = kept.about.key == wish.key
            && kept.about.came >= renewed
            && kept.about.depends.iter().all(same);
        fits.then_some(kept)
    }

    /// Whether an answer can be used without asking the site.
    pub fn is_good(kept: &Kept, wish: &Wish) -> bool {
        match wish.mode {
            Mode::ForceCache | Mode::OnlyIfCached => return true,
            Mode::NoCache => return false,
            Mode::Default | Mode::NoStore | Mode::Reload => {}
        }
        let asked = Rules::of(&wish.headers);
        let most = asked.longest.unwrap_or(u64::MAX);
        let good = good_for(&kept.headers, kept.about.came);
        let age = kept.age(wish.since);
        !asked.ask_first && age.is_some_and(|age| age < most && age < good)
    }

    /// Gets ready to keep an answer, if the site doesn't mind.
    pub fn saving(
        self: &Arc<Self>,
        wish: Wish,
        status: StatusCode,
        url: &Url,
        headers: &HeaderMap,
    ) -> Option<Box<Saving>> {
        let came = now();
        let depends = depends(headers)?;
        let can_ask = headers.contains_key(ETAG) || headers.contains_key(LAST_MODIFIED);
        let asked_for = url.as_str().split('#').next() == wish.url.as_str().split('#').next();
        let fits = headers
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|length| length.to_str().ok()?.parse().ok())
            .is_none_or(|length: usize| length <= LONGEST);
        let keep = status == StatusCode::OK
            && asked_for
            && fits
            && !Rules::of(headers).never
            && (can_ask || good_for(headers, came) > 0);
        let depends = depends.into_iter();
        let depends = depends.map(|name| (wish.said(&name), name));
        let about = About {
            headers: written(headers),
            depends: depends.map(|(said, name)| (name, said)).collect(),
            came,
            key: wish.key,
        };
        keep.then(|| {
            Box::new(Saving {
                cache: Arc::clone(self),
                about,
                turn: self.turn.load(Ordering::Relaxed),
                body: Vec::new(),
                too_long: false,
            })
        })
    }

    /// The site says that an answer is still right. Its new headers count from now on.
    pub fn renew(self: &Arc<Self>, kept: &mut Kept, news: &HeaderMap) {
        for name in news.keys() {
            let name_ = name.as_str();
            let stays = name_.starts_with("content-")
                || matches!(name_, "connection" | "keep-alive" | "transfer-encoding");
            if stays || *name == SET_COOKIE {
                continue;
            }
            kept.headers.remove(name);
            for value in news.get_all(name) {
                kept.headers.append(name.clone(), value.clone());
            }
        }
        kept.about.headers = written(&kept.headers);
        kept.about.came = now();
        let turn = self.turn.load(Ordering::Relaxed);
        self.write(kept.about.clone(), kept.body.clone(), turn);
    }

    /// Forgets the answer to a request that has just changed it.
    pub fn changed(&self, url: &Url, site: &str) {
        for known in [true, false] {
            if let Some(path) = self.path(&key(site, known, url)) {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// From now on, nothing that came for the site of `page` before is used.
    pub fn load_anew(&self, page: &Url) {
        let site = Reader::new(page, false).site;
        // What came in this same second was still asked for by the page before.
        self.renewed().insert(site, now() + 1);
    }

    pub fn clear(&self) {
        self.turn.fetch_add(1, Ordering::Relaxed);
        for file in self.files() {
            let _ = fs::remove_file(file.path());
        }
    }

    /// Deletes what wasn't used for longest, if there is too much.
    pub fn tidy(&self) {
        if self.written.load(Ordering::Relaxed) < LOOK_AFTER {
            return;
        }
        self.written.store(0, Ordering::Relaxed);
        self.keep_only(MOST);
    }

    fn keep_only(&self, most: u64) {
        let mut files: Vec<_> = self
            .files()
            .filter_map(|file| {
                let about = file.metadata().ok()?;
                Some((about.modified().ok()?, about.len(), file.path()))
            })
            .collect();
        let mut all: u64 = files.iter().map(|(_, length, _)| length).sum();
        if all <= most {
            return;
        }
        files.sort();
        for (_, length, path) in files {
            if all <= most / 5 * 4 {
                break;
            }
            if fs::remove_file(path).is_ok() {
                all -= length;
            }
        }
    }

    fn files(&self) -> impl Iterator<Item = fs::DirEntry> {
        let files = self.folder.as_ref().and_then(|it| fs::read_dir(it).ok());
        files.into_iter().flatten().flatten()
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        let name = Sha1::digest(key.as_bytes());
        let name: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
        Some(self.folder.as_ref()?.join(name))
    }

    fn renewed(&self) -> MutexGuard<'_, HashMap<String, u64>> {
        self.renewed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(self: &Arc<Self>, about: About, body: Bytes, turn: usize) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let cache = Arc::clone(self);
        spawn_blocking(move || {
            let Some(path) = cache.path(&about.key) else {
                return;
            };
            let new = path.with_extension(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
            let wrote = write(&new, &about, &body);
            let wanted = cache.turn.load(Ordering::Relaxed) == turn;
            // It takes the place of the old one all at once, so nobody reads half of it.
            if wrote.is_err() || !wanted || fs::rename(&new, path).is_err() {
                let _ = fs::remove_file(new);
            }
            let length = body.len() as u64;
            cache.written.fetch_add(length, Ordering::Relaxed);
        });
    }
}

impl Wish {
    /// Whether it's this or nothing.
    pub fn is_only_kept(&self) -> bool {
        self.mode == Mode::OnlyIfCached
    }

    /// What the request says under a name. Cookies are secret, so only a fingerprint of them is
    /// kept.
    fn said(&self, name: &str) -> Option<String> {
        match name {
            "origin" => self.origin.clone(),
            "cookie" => self.cookies.as_ref().map(|cookies| {
                let sum = Sha1::digest(cookies.as_bytes());
                sum.iter().map(|byte| format!("{byte:02x}")).collect()
            }),
            _ => {
                let values = self.headers.get_all(name).iter();
                let values: Vec<_> = values.map(|value| latin1(value.as_bytes())).collect();
                (!values.is_empty()).then(|| values.join(", "))
            }
        }
    }
}

impl Kept {
    /// Asks the site to send the answer only if it isn't this one any more.
    pub fn ask(&self, headers: &mut HeaderMap) -> bool {
        for (theirs, ours) in [(ETAG, IF_NONE_MATCH), (LAST_MODIFIED, IF_MODIFIED_SINCE)] {
            if let Some(value) = self.headers.get(theirs) {
                headers.insert(ours, value.clone());
            }
        }
        headers.contains_key(IF_NONE_MATCH) || headers.contains_key(IF_MODIFIED_SINCE)
    }

    pub fn reply(self, url: Url) -> Reply {
        let kind = self.headers.get(CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok()).map(str::to_owned);
        Reply {
            url,
            kind,
            body: self.body,
            status: StatusCode::OK,
            headers: self.headers,
        }
    }

    /// In seconds. There is none if the clock was set back since.
    fn age(&self, now: u64) -> Option<u64> {
        let age = self.headers.get(AGE);
        let age = age.and_then(|age| age.to_str().ok()?.trim().parse().ok());
        Some(now.checked_sub(self.about.came)? + age.unwrap_or(0))
    }
}

impl Saving {
    /// Adds a piece of the answer.
    pub fn add(&mut self, piece: &[u8]) {
        self.too_long |= self.body.len() + piece.len() > LONGEST;
        if self.too_long {
            self.body = Vec::new();
        } else {
            self.body.extend_from_slice(piece);
        }
    }

    /// The pieces were all there is.
    pub fn end(mut self) {
        if !self.too_long {
            let body = std::mem::take(&mut self.body);
            self.whole(body.into());
        }
    }

    pub fn whole(self, body: Bytes) {
        if body.len() <= LONGEST {
            self.cache.write(self.about, body, self.turn);
        }
    }
}

/// What `Cache-Control` says.
#[derive(Debug, Default, PartialEq)]
struct Rules {
    /// It must not be kept.
    never: bool,
    /// It can be kept, but the site has to be asked each time.
    ask_first: bool,
    /// For how many seconds it's good.
    longest: Option<u64>,
}

impl Rules {
    fn of(headers: &HeaderMap) -> Self {
        let mut rules = Self::default();
        let mut says = false;
        for value in headers.get_all(CACHE_CONTROL) {
            says = true;
            for word in value.to_str().unwrap_or_default().split(',') {
                let (name, value) = word.split_once('=').unwrap_or((word, ""));
                match name.trim().to_ascii_lowercase().as_str() {
                    "no-store" => rules.never = true,
                    "no-cache" => rules.ask_first = true,
                    "max-age" => {
                        let value = value.trim().trim_matches('"').parse();
                        rules.longest = Some(value.unwrap_or(0));
                    }
                    _ => {}
                }
            }
        }
        if !says && headers.get(PRAGMA).is_some_and(|it| it == "no-cache") {
            rules.ask_first = true;
        }
        rules
    }
}

/// For how many seconds an answer is good.
fn good_for(headers: &HeaderMap, came: u64) -> u64 {
    let rules = Rules::of(headers);
    if rules.ask_first {
        return 0;
    }
    if let Some(longest) = rules.longest {
        return longest;
    }
    let time = |name| headers.get(name).map(|value: &HeaderValue| seconds(value));
    let sent = time(DATE).flatten().unwrap_or(came);
    if let Some(end) = time(EXPIRES) {
        // Sites also write 0 or -1, for something that is never good.
        return end.map_or(0, |end| end.saturating_sub(sent));
    }
    // What hasn't changed for long will most likely stay for a while.
    let changed = time(LAST_MODIFIED).flatten();
    changed.map_or(0, |changed| {
        (sent.saturating_sub(changed) / 10).min(LONGEST_GUESS)
    })
}

/// Reads a time as sites write it, like `Sun, 06 Nov 1994 08:49:37 GMT`.
fn seconds(time: &HeaderValue) -> Option<u64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, date) = time.to_str().ok()?.split_once(", ")?;
    let mut words = date.split([' ', ':']);
    let day: u64 = words.next()?.parse().ok()?;
    let month = words.next()?;
    let month = MONTHS.iter().position(|name| *name == month)? as u64 + 1;
    let year: u64 = words.next()?.parse().ok()?;
    let mut number = || words.next()?.parse::<u64>().ok();
    let (hour, minute, second) = (number()?, number()?, number()?);
    if words.next() != Some("GMT") || year < 1970 || day > 31 || hour > 23 {
        return None;
    }
    // Counts years from March on, so that a leap day is the last day of one.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    Some((days - 719_468) * 86_400 + hour * 3600 + minute * 60 + second)
}

/// The names of what an answer depends on. There are none to tell if it depends on everything.
fn depends(headers: &HeaderMap) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for value in headers.get_all(VARY) {
        for name in value.to_str().ok()?.split(',') {
            match name.trim().to_ascii_lowercase().as_str() {
                "*" => return None,
                // These are the same for every request.
                "" | "accept-encoding" | "user-agent" => {}
                name => names.push(name.to_owned()),
            }
        }
    }
    Some(names)
}

fn key(site: &str, known: bool, url: &Url) -> String {
    let address = url.as_str().split('#').next().unwrap_or_default();
    format!("{site} {} {address}", u8::from(known))
}

/// Cookies in an answer were for that one time.
fn written(headers: &HeaderMap) -> Vec<(String, String)> {
    let headers = headers.iter().filter(|(name, _)| **name != SET_COOKIE);
    let headers = headers.map(|(name, value)| (name.to_string(), latin1(value.as_bytes())));
    headers.collect()
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

fn write(path: &Path, about: &About, body: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let about = serde_json::to_vec(about)?;
    let mut sum = crc32fast::Hasher::new();
    sum.update(&about);
    sum.update(body);
    let length = u32::try_from(about.len()).map_err(io::Error::other)?;
    let mut file = File::create(path)?;
    file.write_all(&length.to_le_bytes())?;
    file.write_all(&sum.finalize().to_le_bytes())?;
    file.write_all(&about)?;
    file.write_all(body)
}

/// Reads a file. A damaged one is deleted.
fn read(path: &Path) -> Option<Kept> {
    let all = Bytes::from(fs::read(path).ok()?);
    let kept = unpack(&all);
    if kept.is_none() {
        let _ = fs::remove_file(path);
        return None;
    }
    let used = fs::metadata(path).and_then(|about| about.modified()).ok();
    if used.is_none_or(|used| used.elapsed().is_ok_and(|since| since > USED_WITHIN)) {
        let file = File::options().write(true).open(path);
        let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
    }
    kept
}

fn unpack(all: &Bytes) -> Option<Kept> {
    let number = |at: usize| Some(u32::from_le_bytes(all.get(at..at + 4)?.try_into().ok()?));
    let (length, sum) = (number(0)? as usize, number(4)?);
    if crc32fast::hash(&all[START..]) != sum {
        return None;
    }
    let end = START.checked_add(length)?;
    let about: About = serde_json::from_slice(all.get(START..end)?).ok()?;
    let mut headers = HeaderMap::new();
    for (name, value) in &about.headers {
        let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        headers.append(name, HeaderValue::from_bytes(&bytes(value)).ok()?);
    }
    let body = all.slice(end..);
    Some(Kept {
        about,
        headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(of: &[(&'static str, &str)]) -> HeaderMap {
        let of = of.iter();
        let of = of.map(|(name, value)| (HeaderName::from_static(name), value.parse().unwrap()));
        of.collect()
    }

    #[test]
    fn sites_say_how_long_something_is_good() {
        const DAY: &str = "Sun, 06 Nov 1994 08:49:37 GMT";
        let good = |of: &[_]| good_for(&headers(of), 784_111_777);
        assert_eq!(seconds(&HeaderValue::from_static(DAY)), Some(784_111_777));
        let leap = HeaderValue::from_static("Thu, 29 Feb 2024 23:59:59 GMT");
        assert_eq!(seconds(&leap), Some(1_709_251_199));
        assert_eq!(seconds(&HeaderValue::from_static("-1")), None);

        assert_eq!(good(&[]), 0);
        assert_eq!(good(&[("cache-control", "public, max-age=60")]), 60);
        assert_eq!(good(&[("cache-control", "max-age=60, no-cache")]), 0);
        assert_eq!(good(&[("cache-control", "Max-Age=\"60\"")]), 60);
        let later = "Sun, 06 Nov 1994 09:49:37 GMT";
        assert_eq!(good(&[("date", DAY), ("expires", later)]), 3600);
        assert_eq!(good(&[("date", later), ("expires", DAY)]), 0);
        assert_eq!(good(&[("expires", "0")]), 0);
        let both = [("cache-control", "max-age=5"), ("expires", later)];
        assert_eq!(good(&both), 5);
        // Nothing but its last change is known: a tenth of the time since.
        let before = "Sat, 05 Nov 1994 08:49:37 GMT";
        assert_eq!(good(&[("date", DAY), ("last-modified", before)]), 8640);
        let long_ago = [
            ("date", DAY),
            ("last-modified", "Thu, 01 Jan 1970 00:00:00 GMT"),
        ];
        assert_eq!(good(&long_ago), LONGEST_GUESS);
    }

    #[test]
    fn answers_can_depend_on_the_question() {
        let on = |text: &str| depends(&headers(&[("vary", text)]));
        assert_eq!(on("Accept-Encoding"), Some(Vec::new()));
        assert_eq!(on("Origin, Cookie").unwrap(), ["origin", "cookie"]);
        assert_eq!(on("*"), None);
    }

    #[test]
    fn damaged_files_are_thrown_away() {
        let name = format!("crust-cache-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("one");
        let about = About {
            key: "a".to_owned(),
            headers: vec![("etag".to_owned(), "\"caf\u{e9}\"".to_owned())],
            depends: Vec::new(),
            came: 5,
        };
        write(&path, &about, b"what it said").unwrap();
        let kept = read(&path).unwrap();
        assert_eq!(kept.body, "what it said");
        assert_eq!(kept.headers[ETAG].as_bytes(), b"\"caf\xe9\"");

        let mut all = fs::read(&path).unwrap();
        *all.last_mut().unwrap() ^= 1;
        for damaged in [&all[..], &all[..all.len() / 2], &all[..3], b""] {
            fs::write(&path, damaged).unwrap();
            assert!(read(&path).is_none());
        }
        assert!(!path.exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_was_not_used_for_longest_goes_first() {
        let name = format!("crust-cache-tidy-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let cache = Cache::new(Some(folder.clone()));
        for (age, name) in ["new", "older", "oldest"].iter().enumerate() {
            fs::write(folder.join(name), [0; 100]).unwrap();
            let file = File::options().write(true).open(folder.join(name)).unwrap();
            let used = SystemTime::now() - Duration::from_secs(60 * age as u64);
            file.set_modified(used).unwrap();
        }
        cache.keep_only(300);
        assert_eq!(cache.files().count(), 3);
        cache.keep_only(260);
        let left = cache.files().map(|file| file.file_name());
        let mut left: Vec<_> = left.collect();
        left.sort();
        assert_eq!(left, ["new", "older"]);
        fs::remove_dir_all(folder).unwrap();
    }
}
