//! Loads everything pages ask for, except what the ad blocker names.

use blitz_traits::net::{Body, Bytes, Method, NetHandler, NetProvider, NetWaker, Request, Url};
use blitz_vibey_script::{DefaultScriptFetcher, FetchError, ScriptFetcher};
use crust_blocker::Blocker;
use data_url::DataUrl;
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use reqwest::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CONTENT_TYPE, HeaderMap, ORIGIN};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use std::{fmt, fs, io};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

/// A short list that ships with Crust, so the first start is already protected.
const STARTER_LIST: &str = include_str!("../../crates/crust/lists/starter.txt");
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Crust/0.1";
const PER_SITE: usize = 8;
/// Scripts stop the window while they wait, so they can't wait long.
const SCRIPT_WAIT: Duration = Duration::from_secs(10);

/// What came back for a request.
pub struct Reply {
    pub url: Url,
    pub kind: Option<String>,
    pub body: Bytes,
    headers: HeaderMap,
}

impl Reply {
    fn local(url: Url, kind: Option<String>, body: Vec<u8>) -> Self {
        let headers = HeaderMap::new();
        let body = body.into();
        Self {
            url,
            kind,
            body,
            headers,
        }
    }

    /// The body as text, in the encoding the server or the page names.
    pub fn text(&self) -> String {
        decode(&self.body, self.kind.as_deref())
    }
}

#[derive(Debug)]
pub enum Failure {
    Blocked,
    NotAllowed,
    Status(u16),
    Other(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blocked => f.write_str("Crust's ad blocker stopped this"),
            Self::NotAllowed => f.write_str("this page isn't allowed to load that"),
            Self::Status(404) => f.write_str("the page doesn't exist (error 404)"),
            Self::Status(code) => write!(f, "the site answered with error {code}"),
            Self::Other(reason) => f.write_str(reason),
        }
    }
}

pub struct Net {
    /// Used between a site and itself. Keeps cookies.
    own: reqwest::Client,
    /// Used for everything else. Never has cookies, so nobody can follow you
    /// from site to site with them.
    guest: reqwest::Client,
    runtime: Handle,
    waker: Arc<dyn NetWaker>,
    blocker: Blocker,
    stopped: AtomicUsize,
    sites: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// What sites saved with `localStorage`, until Crust closes.
    storage: Mutex<HashMap<String, String>>,
}

impl Net {
    pub fn new(runtime: Handle, waker: Arc<dyn NetWaker>, lists: Option<&Path>) -> Arc<Self> {
        let client = || {
            reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(Duration::from_secs(15))
        };
        let mut filters = vec![STARTER_LIST.to_owned()];
        if let Some(files) = lists.and_then(|folder| fs::read_dir(folder).ok()) {
            let texts = files
                .flatten()
                .map(|file| file.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
                .filter_map(|path| fs::read_to_string(path).ok());
            filters.extend(texts);
        }
        Arc::new(Self {
            own: client().cookie_store(true).build().expect("TLS is set up"),
            guest: client().build().expect("TLS is set up"),
            runtime,
            waker,
            blocker: Blocker::new(filters.iter().map(String::as_str)),
            stopped: AtomicUsize::new(0),
            sites: Mutex::default(),
            storage: Mutex::default(),
        })
    }

    /// How many requests the ad blocker has stopped since Crust started.
    pub fn stopped(&self) -> usize {
        self.stopped.load(Ordering::Relaxed)
    }

    /// What a site's scripts saved, as JSON.
    pub fn saved_by(&self, site: &str) -> String {
        let storage = self.storage.lock().expect("no panics while held");
        storage
            .get(site)
            .cloned()
            .unwrap_or_else(|| "{}".to_owned())
    }

    pub fn save_for(&self, site: &str, items: String) {
        let mut storage = self.storage.lock().expect("no panics while held");
        storage.insert(site.to_owned(), items);
    }

    /// Style rules that hide what is left of ads on `page`.
    pub fn hiding_rules(&self, page: &Url) -> String {
        if !is_web(page) {
            return String::new();
        }
        // One rule each, so a selector the engine doesn't know can't cancel the rest.
        self.blocker
            .hidden_elements(page.as_str())
            .iter()
            .map(|selector| format!("{selector}{{display:none!important}}\n"))
            .collect()
    }

    /// Opens a page. `from` is the page that asked for it, if one did.
    pub async fn visit(
        self: &Arc<Self>,
        request: Request,
        from: Option<Url>,
    ) -> Result<Reply, Failure> {
        let net = Arc::clone(self);
        let other_site = from
            .as_ref()
            .is_some_and(|from| !same_site(from, &request.url));
        // Another site may link here, but it may not act with your cookies.
        let client = if other_site && request.method != Method::GET {
            &self.guest
        } else {
            &self.own
        };
        let client = client.clone();
        let sender = from.map(|page| page.origin().ascii_serialization());
        let origin = sender.filter(|_| request.method != Method::GET);
        self.runtime
            .spawn(async move { net.send(client, request, origin).await })
            .await
            .map_err(|error| Failure::Other(error.to_string()))?
    }

    /// Loads a part of `page`, such as a script or an image.
    pub async fn part(
        self: &Arc<Self>,
        mut request: Request,
        page: Option<Url>,
        kind: &'static str,
    ) -> Result<Reply, Failure> {
        if let Some(page) = &page {
            self.check(&mut request.url, page, kind)?;
        }
        let same = page.is_some_and(|page| same_site(&page, &request.url));
        let client = if same { &self.own } else { &self.guest }.clone();
        let net = Arc::clone(self);
        self.runtime
            .spawn(async move { net.send(client, request, None).await })
            .await
            .map_err(|error| Failure::Other(error.to_string()))?
    }

    /// Loads something a script on `page` wants to read.
    async fn read(self: &Arc<Self>, mut url: Url, page: &Url) -> Result<Reply, Failure> {
        self.check(&mut url, page, "xmlhttprequest")?;
        let same = page.origin() == url.origin();
        let origin = page.origin().ascii_serialization();
        let client = if same { &self.own } else { &self.guest }.clone();
        let header = (!same).then(|| origin.clone());
        let reply = self.send(client, Request::get(url), header).await?;
        let allowed = if same {
            // A redirect may have led to a site this page can't read.
            reply.url.origin() == page.origin()
        } else {
            let answer = reply.headers.get(ACCESS_CONTROL_ALLOW_ORIGIN);
            answer.is_some_and(|value| value == "*" || value.as_bytes() == origin.as_bytes())
        };
        allowed.then_some(reply).ok_or(Failure::NotAllowed)
    }

    /// Applies the rules every part of a page has to follow.
    fn check(&self, url: &mut Url, page: &Url, kind: &str) -> Result<(), Failure> {
        match url.scheme() {
            "data" => return Ok(()),
            "file" if page.scheme() == "file" => return Ok(()),
            "http" if page.scheme() == "https" => {
                let _ = url.set_scheme("https");
            }
            "http" | "https" => {}
            _ => return Err(Failure::NotAllowed),
        }
        if is_web(page)
            && self
                .blocker
                .blocks(url.as_str(), page.as_str(), kind)
                .unwrap_or(false)
        {
            self.stopped.fetch_add(1, Ordering::Relaxed);
            return Err(Failure::Blocked);
        }
        Ok(())
    }

    async fn send(
        &self,
        client: reqwest::Client,
        request: Request,
        origin: Option<String>,
    ) -> Result<Reply, Failure> {
        let other = |error: &dyn fmt::Display| Failure::Other(error.to_string());
        match request.url.scheme() {
            "data" => {
                let data =
                    DataUrl::process(request.url.as_str()).map_err(|e| other(&format!("{e:?}")))?;
                let (body, _) = data.decode_to_vec().map_err(|e| other(&format!("{e:?}")))?;
                let kind = data.mime_type().to_string();
                return Ok(Reply::local(request.url, Some(kind), body));
            }
            "file" => {
                let path = request
                    .url
                    .to_file_path()
                    .map_err(|()| other(&"not a file"))?;
                let body = fs::read(path).map_err(|error| other(&error))?;
                return Ok(Reply::local(request.url, None, body));
            }
            "http" | "https" => {}
            scheme => {
                return Err(Failure::Other(format!(
                    "Crust can't open {scheme} addresses"
                )));
            }
        }
        let site = request.url.host_str().unwrap_or_default().to_owned();
        let turns = {
            let mut sites = self.sites.lock().expect("no panics while held");
            Arc::clone(
                sites
                    .entry(site)
                    .or_insert_with(|| Arc::new(Semaphore::new(PER_SITE))),
            )
        };
        let _turn = turns.acquire().await.map_err(|error| other(&error))?;
        let mut call = client
            .request(request.method, request.url)
            .headers(request.headers);
        if let Some(origin) = origin {
            call = call.header(ORIGIN, origin);
        }
        call = match (request.body, request.content_type) {
            (Body::Empty, _) => call,
            (Body::Bytes(bytes), kind) => match kind {
                Some(kind) => call.header(CONTENT_TYPE, kind).body(bytes),
                None => call.body(bytes),
            },
            (Body::Form(_), Some(kind)) if kind.starts_with("multipart/") => {
                return Err(Failure::Other("Crust can't upload files yet".to_owned()));
            }
            (Body::Form(form), _) => call.form(&form),
        };
        let reply = call
            .send()
            .await
            .map_err(|error| other(&describe(&error)))?;
        let status = reply.status();
        let url = reply.url().clone();
        let headers = reply.headers().clone();
        let kind = headers
            .get(CONTENT_TYPE)
            .and_then(|kind| kind.to_str().ok());
        let kind = kind.map(str::to_owned);
        let body = reply
            .bytes()
            .await
            .map_err(|error| other(&describe(&error)))?;
        // Many sites send a helpful page along with an error.
        if !status.is_success() && (body.is_empty() || !is_html(kind.as_deref())) {
            return Err(Failure::Status(status.as_u16()));
        }
        Ok(Reply {
            url,
            kind,
            body,
            headers,
        })
    }
}

/// The innermost reason, which is the one that says what went wrong.
fn describe(error: &reqwest::Error) -> String {
    let mut reason: &dyn std::error::Error = error;
    while let Some(deeper) = reason.source() {
        reason = deeper;
    }
    reason.to_string()
}

pub fn is_html(kind: Option<&str>) -> bool {
    kind.is_none_or(|kind| kind.starts_with("text/html") || kind.starts_with("application/xhtml"))
}

pub fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Strict on purpose: `www.example.com` and `cdn.example.com` count as two sites.
fn same_site(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme() && a.host() == b.host()
}

fn decode(body: &[u8], kind: Option<&str>) -> String {
    let label = |text: &str| {
        let (_, rest) = text.split_once("charset=")?;
        let name = rest.trim_start_matches(['"', '\'']);
        let end = name
            .find(['"', '\'', ';', ' ', '>', '/'])
            .unwrap_or(name.len());
        Encoding::for_label(&name.as_bytes()[..end])
    };
    let encoding = kind
        .and_then(|kind| label(&kind.to_ascii_lowercase()))
        .or_else(|| {
            let start = &body[..body.len().min(1024)];
            label(&String::from_utf8_lossy(start).to_ascii_lowercase())
        })
        .unwrap_or(if std::str::from_utf8(body).is_ok() {
            UTF_8
        } else {
            WINDOWS_1252
        });
    encoding.decode(body).0.into_owned()
}

/// What an address most likely is, in the filter lists' words.
fn guess_kind(url: &Url) -> &'static str {
    let ending = url.path().rsplit('.').next().unwrap_or_default();
    match ending.to_ascii_lowercase().as_str() {
        "css" => "stylesheet",
        "js" | "mjs" => "script",
        "woff" | "woff2" | "ttf" | "otf" => "font",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "ico" => "image",
        _ => "other",
    }
}

/// Loads the pictures, styles and fonts of one page, or of Crust's own window.
pub struct Parts {
    pub net: Arc<Net>,
    pub page: Option<Url>,
}

impl NetProvider for Parts {
    fn fetch(&self, doc_id: usize, mut request: Request, handler: Box<dyn NetHandler>) {
        let (net, page) = (Arc::clone(&self.net), self.page.clone());
        self.net.runtime.spawn(async move {
            let signal = request.signal.take();
            let address = request.url.to_string();
            let kind = guess_kind(&request.url);
            let result = net.part(request, page, kind).await;
            if signal.is_some_and(|signal| signal.aborted()) {
                handler.error(address, "stopped".to_owned());
            } else {
                match result {
                    Ok(reply) => handler.bytes(reply.url.to_string(), reply.body),
                    Err(error) => handler.error(address, error.to_string()),
                }
            }
            net.waker.wake(doc_id);
        });
    }
}

/// Gives a page's scripts the other scripts and data they ask for.
pub struct Scripts {
    pub net: Arc<Net>,
    pub page: Url,
    /// Scripts the page names, loaded ahead of time.
    pub ready: HashMap<Url, String>,
}

impl ScriptFetcher for Scripts {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        if let Some(code) = self.ready.get(url) {
            return Ok(code.clone());
        }
        if !is_web(url) {
            return DefaultScriptFetcher.fetch(url);
        }
        let (sender, receiver) = mpsc::channel();
        let (net, page, wanted) = (Arc::clone(&self.net), self.page.clone(), url.clone());
        self.net.runtime.spawn(async move {
            let _ = sender.send(net.read(wanted, &page).await);
        });
        match receiver.recv_timeout(SCRIPT_WAIT) {
            Ok(Ok(reply)) => Ok(reply.text()),
            Ok(Err(Failure::Status(404))) => Err(FetchError::Io(io::ErrorKind::NotFound.into())),
            Ok(Err(Failure::NotAllowed | Failure::Blocked)) => {
                Err(FetchError::Forbidden(url.clone()))
            }
            Ok(Err(error)) => Err(FetchError::InvalidData(error.to_string())),
            Err(_) => Err(FetchError::Io(io::ErrorKind::TimedOut.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn reads_text_in_the_named_encoding() {
        assert_eq!(decode("café".as_bytes(), None), "café");
        assert_eq!(decode(b"caf\xe9", None), "café");
        assert_eq!(
            decode(b"\xcf\xf0\xe8", Some("text/html; charset=windows-1251")),
            "При"
        );
        let page = b"<meta charset=\"windows-1251\">\xcf\xf0\xe8";
        assert!(decode(page, Some("text/html")).ends_with("При"));
    }

    #[test]
    fn cookies_stay_with_their_own_site() {
        assert!(same_site(
            &url("https://a.test/x"),
            &url("https://a.test/y")
        ));
        assert!(!same_site(&url("https://a.test/"), &url("https://b.test/")));
        assert!(!same_site(&url("https://a.test/"), &url("http://a.test/")));
    }
}
