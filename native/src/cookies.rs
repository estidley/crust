//! The cookie jar. Scripts can use it too, but never see cookies that sites
//! keep from them.
//!
//! Cookies that sites want kept are saved for the next start, encrypted with the Windows account.
//! Windows opened as incognito save nothing.

use crate::settings::sealed;
use crate::storage::write;
use addr::parse_domain_name;
use blitz_traits::net::Url;
use cookie_store::serde::json;
use cookie_store::{Cookie, CookieStore};
use reqwest::header::HeaderValue;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub struct Cookies {
    jar: Mutex<CookieStore>,
    /// Where they are saved, if at all.
    file: Option<PathBuf>,
    changed: AtomicBool,
    /// Held while saving, so that it happens once at a time.
    saving: Mutex<()>,
}

impl Cookies {
    fn jar(&self) -> MutexGuard<'_, CookieStore> {
        self.jar.lock().expect("no panics while held")
    }

    /// Takes the cookies along that were saved in `folder`.
    pub fn open(folder: Option<&Path>) -> Self {
        let file = folder.map(|folder| folder.join("Cookies"));
        let jar = file.as_deref().and_then(read_file).unwrap_or_default();
        Self {
            jar: Mutex::new(jar),
            file,
            changed: AtomicBool::new(false),
            saving: Mutex::default(),
        }
    }

    /// Saves them, if there is something new.
    pub fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let _saving = self.saving.lock().expect("no panics while held");
        if !self.changed.swap(false, Ordering::Relaxed) {
            return;
        }
        let mut text = Vec::new();
        // Leaves out cookies that are only for as long as the browser runs.
        if json::save(&self.jar(), &mut text).is_err() {
            return;
        }
        if !write(file, &text) {
            // The disk may be full for now.
            self.changed.store(true, Ordering::Relaxed);
        }
    }

    pub fn clear(&self) {
        self.jar().clear();
        self.changed.store(true, Ordering::Relaxed);
    }

    /// What `document.cookie` says on `page`.
    pub fn for_scripts(&self, page: &Url) -> String {
        let jar = self.jar();
        let mine = jar.matches(page).into_iter();
        let open = mine.filter(|cookie| !cookie.http_only().unwrap_or(false));
        let pairs = open.map(|cookie| format!("{}={}", cookie.name(), cookie.value()));
        pairs.collect::<Vec<_>>().join("; ")
    }

    pub fn set_by_script(&self, text: &str, page: &Url) {
        let Some(cookie) = read(text, page).filter(|new| !new.http_only().unwrap_or(false)) else {
            return;
        };
        let mut jar = self.jar();
        let taken = jar
            .matches(page)
            .iter()
            .any(|old| old.name() == cookie.name() && old.http_only().unwrap_or(false));
        if !taken {
            let _ = jar.insert(cookie, page);
            self.changed.store(true, Ordering::Relaxed);
        }
    }
}

impl reqwest::cookie::CookieStore for Cookies {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let mut jar = self.jar();
        for cookie in headers.filter_map(|text| read(text.to_str().ok()?, url)) {
            // It fails for cookies meant for another site, which is the point.
            let _ = jar.insert(cookie, url);
            self.changed.store(true, Ordering::Relaxed);
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let jar = self.jar();
        let pairs = jar.get_request_values(url);
        let pairs = pairs.map(|(name, value)| format!("{name}={value}"));
        let line = pairs.collect::<Vec<_>>().join("; ");
        (!line.is_empty()).then(|| HeaderValue::from_str(&line).ok())?
    }
}

fn read_file(file: &Path) -> Option<CookieStore> {
    let text = sealed::turn(&fs::read(file).ok()?, false)?;
    json::load(text.as_slice()).ok()
}

/// Refuses cookies for a whole ending such as `com` or `co.uk`, because every
/// site under it could read them.
fn read(text: &str, url: &Url) -> Option<Cookie<'static>> {
    let cookie = Cookie::parse(text.to_owned(), url).ok()?;
    let domain = cookie.domain().map(|domain| domain.trim_start_matches('.'));
    let shared = domain.is_some_and(|domain| {
        url.host_str() != Some(domain)
            && !parse_domain_name(domain).is_ok_and(|name| name.root().is_some())
    });
    (!shared).then_some(cookie)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::cookie::CookieStore as _;

    #[test]
    fn cookies_stay_after_closing() {
        let folder = std::env::temp_dir().join(format!("crust-cookies-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let page = Url::parse("https://example.com/").unwrap();
        let cookies = Cookies::open(Some(&folder));
        cookies.set_by_script("kept=1; max-age=600", &page);
        cookies.set_by_script("short=1", &page);
        cookies.save();
        let raw = fs::read(folder.join("Cookies")).unwrap();
        assert!(!raw.windows(4).any(|part| part == b"kept"), "not encrypted");
        let cookies = Cookies::open(Some(&folder));
        assert_eq!(cookies.for_scripts(&page), "kept=1");
        cookies.clear();
        cookies.save();
        assert_eq!(Cookies::open(Some(&folder)).for_scripts(&page), "");
        fs::remove_dir_all(&folder).unwrap();
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn set(jar: &Cookies, text: &str, from: &str) {
        let header = HeaderValue::from_str(text).unwrap();
        jar.set_cookies(&mut [header].iter(), &url(from));
    }

    #[test]
    fn scripts_cannot_see_or_replace_protected_cookies() {
        let (jar, page) = (Cookies::default(), url("https://a.test/"));
        set(&jar, "session=secret; HttpOnly", "https://a.test/");
        set(&jar, "color=brown", "https://a.test/");
        jar.set_by_script("session=stolen", &page);
        jar.set_by_script("more=1; HttpOnly", &page);
        assert_eq!(jar.for_scripts(&page), "color=brown");
        let sent = jar.cookies(&page).unwrap();
        assert!(sent.to_str().unwrap().contains("session=secret"));
        assert_eq!(jar.cookies(&url("https://b.test/")), None);
    }

    #[test]
    fn cookies_cannot_cover_many_sites() {
        let jar = Cookies::default();
        set(&jar, "a=1; Domain=co.uk", "https://shop.co.uk/");
        set(&jar, "b=1; Domain=com", "https://shop.com/");
        set(&jar, "c=1; Domain=other.com", "https://shop.com/");
        set(&jar, "d=1; Domain=shop.com", "https://www.shop.com/");
        assert_eq!(jar.cookies(&url("https://else.co.uk/")), None);
        assert_eq!(jar.cookies(&url("https://shop.com/")).unwrap(), "d=1");
    }
}
