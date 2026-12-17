//! The cookie jar. Scripts can use it too, but never see cookies that sites
//! keep from them.

use addr::parse_domain_name;
use blitz_traits::net::Url;
use cookie_store::{Cookie, CookieStore};
use reqwest::header::HeaderValue;
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub struct Cookies(Mutex<CookieStore>);

impl Cookies {
    fn jar(&self) -> MutexGuard<'_, CookieStore> {
        self.0.lock().expect("no panics while held")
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
        }
    }
}

impl reqwest::cookie::CookieStore for Cookies {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let mut jar = self.jar();
        for cookie in headers.filter_map(|text| read(text.to_str().ok()?, url)) {
            // It fails for cookies meant for another site, which is the point.
            let _ = jar.insert(cookie, url);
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
