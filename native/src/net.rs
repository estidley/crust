//! Loads everything pages ask for, except what the ad blocker names.

use crate::ahead::{self, Ahead};
use crate::asks::latin1;
use crate::bridge::Postman;
use crate::cache::{Cache, Reader, Saving};
use crate::cookies::Cookies;
use crate::database;
use crate::downloads::{self, Downloads};
use crate::media;
use crate::page::{Order, Orders};
use crate::shields::Shields;
use crate::storage::Storage;
use blitz_traits::net::{Body, Bytes, Method, NetHandler, NetProvider, NetWaker, Request, Url};
use blitz_vibey_script::{DefaultScriptFetcher, FetchError, ParsedScript, ScriptFetcher};
use data_url::DataUrl;
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use reqwest::cookie::CookieStore;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_TYPE, HeaderMap, LOCATION, ORIGIN, RANGE};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::Duration;
use std::{fmt, fs, io};
use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

/// Sites that don't know a browser send it a version for old ones, which is bigger and slower.
/// Like most browsers, Crust therefore also names one that sites know.
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Crust/0.1";
const PER_SITE: usize = 8;
/// Scripts stop the window while they wait, so they can't wait long.
const SCRIPT_WAIT: Duration = Duration::from_secs(10);
const MOST_REDIRECTS: usize = 10;

/// What came back for a request.
pub struct Reply {
    pub url: Url,
    pub kind: Option<String>,
    pub body: Bytes,
    pub status: StatusCode,
    pub headers: HeaderMap,
}

impl Reply {
    pub fn is_picture(&self) -> bool {
        let kind = self.kind.as_deref();
        kind.is_some_and(|kind| kind.starts_with("image/"))
    }

    fn local(url: Url, kind: Option<String>, body: Vec<u8>) -> Self {
        let headers = HeaderMap::new();
        let body = body.into();
        Self {
            url,
            kind,
            body,
            status: StatusCode::OK,
            headers,
        }
    }

    /// The body as text, in the encoding the server or the page names.
    pub fn text(&self) -> String {
        decode(&self.body, self.kind.as_deref())
    }

    /// Fails if the site answered with an error.
    pub fn sound(self) -> Result<Self, Failure> {
        if self.status.is_success() {
            Ok(self)
        } else {
            Err(Failure::Status(self.status.as_u16()))
        }
    }

    /// Pages are shown even with an error code, because many sites send a
    /// helpful page along with it.
    fn worth_showing(self) -> Result<Self, Failure> {
        let helps = !self.body.is_empty() && is_html(self.kind.as_deref());
        if helps { Ok(self) } else { self.sound() }
    }
}

#[derive(Debug)]
pub enum Failure {
    Blocked,
    NotAllowed,
    /// It is a file, which is being saved. Or it was, and nobody wants it any more.
    Saving,
    Status(u16),
    Other(String),
}

impl Failure {
    pub fn other<T: fmt::Display>(reason: T) -> Self {
        Self::Other(reason.to_string())
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blocked => f.write_str("Crust's ad blocker stopped this"),
            Self::NotAllowed => f.write_str("this page isn't allowed to load that"),
            Self::Saving => f.write_str("it is a file, which Crust saves"),
            Self::Status(404) => f.write_str("the page doesn't exist (error 404)"),
            Self::Status(code) => write!(f, "the site answered with error {code}"),
            Self::Other(reason) => f.write_str(reason),
        }
    }
}

/// A page that is loading, and what it will be opened as.
type Early = (Url, JoinHandle<Result<Reply, Failure>>);

pub struct Net {
    /// For opening pages. Keeps cookies.
    open: Client,
    /// For what a page loads from its own site. Stops where another site starts.
    own: Client,
    /// For cross-site requests when Shields explicitly allows all cookies.
    cross_cookies: Client,
    /// For everything else. Never has cookies, so nobody can follow you from
    /// site to site with them.
    guest: Client,
    /// For `WebSocket`s, which need an older kind of connection.
    pub line: Client,
    pub cookies: Arc<Cookies>,
    pub shields: Arc<Shields>,
    pub downloads: Arc<Downloads>,
    runtime: Handle,
    waker: Arc<dyn NetWaker>,
    orders: Mutex<Option<Orders>>,
    sites: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// The first page, which starts loading before the window is there.
    early: Mutex<Option<Early>>,
    pub storage: Arc<Storage>,
    pub cache: Arc<Cache>,
    pub ahead: Arc<Ahead>,
    /// Hosts (`host` or `host:port`) whose HTTPS upgrade failed and fell back to HTTP.
    no_upgrade_hosts: Mutex<HashSet<String>>,
}

fn upgrade_host_key(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

impl Net {
    /// `folder` is where cookies are kept, unless nothing is.
    pub fn new(
        runtime: Handle,
        waker: Arc<dyn NetWaker>,
        shields: Arc<Shields>,
        downloads: Arc<Downloads>,
        folder: Option<&Path>,
    ) -> Arc<Self> {
        let client = || {
            Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(Duration::from_secs(15))
        };
        let cookies = Arc::new(Cookies::open(folder));
        let storage = Arc::new(Storage::open(folder));
        let cache = Cache::new(folder.map(|folder| folder.join("Cache")));
        let ahead = Arc::new(Ahead::default());
        let kept = (Arc::clone(&cookies), Arc::clone(&storage));
        let tidied = (Arc::clone(&cache), Arc::clone(&ahead));
        if folder.is_some() {
            // Its own thread, because closing Crust would wait for one of the runtime's.
            let saving = std::thread::Builder::new().name("saving".to_owned());
            let saving = saving.spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    kept.0.save();
                    kept.1.save();
                    tidied.0.tidy();
                    tidied.1.save(tidied.0.folder());
                }
            });
            saving.expect("Windows can start threads");
        }
        let stay = Policy::custom(|step| {
            let before = step.previous();
            let last = before.last();
            if before.len() < MOST_REDIRECTS && last.is_some_and(|last| same_site(last, step.url()))
            {
                step.follow()
            } else {
                step.stop()
            }
        });
        Arc::new(Self {
            open: client()
                .cookie_provider(Arc::clone(&cookies))
                .build()
                .expect("TLS is set up"),
            own: client()
                .cookie_provider(Arc::clone(&cookies))
                .redirect(stay)
                .build()
                .expect("TLS is set up"),
            cross_cookies: client()
                .cookie_provider(Arc::clone(&cookies))
                .build()
                .expect("TLS is set up"),
            guest: client().build().expect("TLS is set up"),
            line: client()
                .http1_only()
                .redirect(Policy::none())
                .build()
                .expect("TLS is set up"),
            cookies,
            shields,
            downloads,
            runtime,
            waker,
            orders: Mutex::default(),
            sites: Mutex::default(),
            early: Mutex::default(),
            storage,
            cache,
            ahead,
            no_upgrade_hosts: Mutex::default(),
        })
    }

    /// Registers the window's order channel so live blocked-count updates wake the chrome.
    pub fn set_orders(&self, orders: Orders) {
        *self.orders.lock().expect("no panics while held") = Some(orders);
    }

    /// Tells the window that something it shows has changed.
    pub fn refresh(&self) {
        self.notify_blocked();
    }

    pub fn notify_blocked(&self) {
        if let Some(orders) = self.orders.lock().expect("no panics while held").as_ref() {
            let _ = orders.0.send((0, Order::RefreshChrome));
        }
    }

    /// Does something without holding up the window.
    pub fn start(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(task);
    }

    /// How many requests the ad blocker has stopped since Crust started.
    pub fn stopped(&self) -> usize {
        self.shields.total_blocked()
    }

    /// Writes down cookies and what sites saved.
    pub fn save(&self) {
        self.cookies.save();
        self.storage.save();
    }

    /// Forgets cookies and everything sites saved.
    pub fn forget_sites(&self) {
        self.cookies.clear();
        self.storage.clear();
        self.ahead.clear();
        self.cache.clear();
        database::clear();
        self.save();
    }

    /// Style rules that hide what is left of ads on `page`.
    pub fn hiding_rules(&self, page: &Url) -> String {
        if !is_web(page) {
            return String::new();
        }
        self.shields.hiding_rules(page)
    }

    /// Starts loading a page that will be opened in a moment.
    pub fn visit_early(self: &Arc<Self>, url: &Url) {
        if is_web(url) {
            self.read_ahead(url);
        }
        let (net, request) = (Arc::clone(self), Request::get(url.clone()));
        let reader = Reader::new(url, true);
        let task = async move {
            net.send_page(&net.open, request, None, &reader)
                .await?
                .worth_showing()
        };
        let mut early = self.early.lock().expect("no panics while held");
        *early = is_web(url).then(|| (url.clone(), self.runtime.spawn(task)));
    }

    /// Opens a page. `from` is the page that asked for it, if one did.
    pub async fn visit(
        self: &Arc<Self>,
        request: Request,
        from: Option<Url>,
    ) -> Result<Reply, Failure> {
        let early = self.early.lock().expect("no panics while held").take();
        if let Some((_, task)) = early.filter(|(url, _)| *url == request.url) {
            return task.await.map_err(Failure::other)?;
        }
        if is_web(&request.url) {
            self.read_ahead(&request.url);
        }
        let net = Arc::clone(self);
        let sends = request.method != Method::GET;
        let from = from.filter(|_| sends);
        let task = async move {
            if is_web(&request.url) {
                net.shields.begin_page(&request.url);
            }
            let policy = net.shields.effective_for_url(&request.url);
            // Another site may link here, but it may not act with your cookies.
            let other = from
                .as_ref()
                .is_some_and(|from| !same_site(from, &request.url));
            let allow_cookies = policy.should_send_cookies(!other);
            let client = if allow_cookies { &net.open } else { &net.guest };
            let origin = from.as_ref().map(origin_of);
            let reader = Reader::new(&request.url, allow_cookies);

            let host_key = upgrade_host_key(&request.url);
            let skip_upgrade = host_key.as_ref().is_some_and(|k| {
                net.no_upgrade_hosts
                    .lock()
                    .expect("no panics while held")
                    .contains(k)
            });
            if !skip_upgrade && policy.should_upgrade_https(&request.url) {
                let mut upgraded_url = request.url.clone();
                if upgraded_url.set_scheme("https").is_ok() {
                    let mut upgraded_req = Request::get(upgraded_url.clone());
                    upgraded_req.method = request.method.clone();
                    upgraded_req.headers = request.headers.clone();
                    upgraded_req.content_type = request.content_type.clone();
                    if matches!(request.body, Body::Empty) {
                        let reply = net
                            .send_page(client, upgraded_req, origin.clone(), &reader)
                            .await;
                        if matches!(reply, Err(Failure::Saving)) {
                            return reply;
                        }
                        if let Ok(reply) = reply {
                            if let Some(k) = &host_key {
                                net.no_upgrade_hosts
                                    .lock()
                                    .expect("no panics while held")
                                    .remove(k);
                            }
                            net.shields.begin_page(&reply.url);
                            return reply.worth_showing();
                        }
                        if let Some(k) = host_key {
                            net.no_upgrade_hosts
                                .lock()
                                .expect("no panics while held")
                                .insert(k);
                        }
                    }
                }
            }

            let reply = net.send_page(client, request, origin, &reader).await?;
            if is_web(&reply.url) {
                net.shields.begin_page(&reply.url);
            }
            reply.worth_showing()
        };
        self.runtime.spawn(task).await.map_err(Failure::other)?
    }

    /// Loads a part of `page`, such as a script or an image.
    pub async fn part(
        self: &Arc<Self>,
        request: Request,
        page: Option<Url>,
        kind: &'static str,
    ) -> Result<Reply, Failure> {
        self.part_for(request, page, kind, None).await
    }

    /// Like `part`. With `origin`, the other site hears who wants to read its answer.
    pub async fn part_for(
        self: &Arc<Self>,
        mut request: Request,
        page: Option<Url>,
        kind: &'static str,
        origin: Option<String>,
    ) -> Result<Reply, Failure> {
        if let Some(page) = &page {
            self.check(&mut request.url, page, kind)?;
        }
        let same = page
            .as_ref()
            .is_some_and(|page| same_site(page, &request.url));
        let allow_cookies = page
            .as_ref()
            .is_some_and(|page| self.sends_cookies(page, &request.url));
        let reader = page.map(|page| Reader::new(&page, allow_cookies));
        let net = Arc::clone(self);
        let task = async move {
            let reader = reader.as_ref();
            let reply = if allow_cookies && !same {
                net.send(&net.cross_cookies, request, origin, reader)
                    .await?
            } else {
                net.ask(allow_cookies && same, request, origin, reader)
                    .await?
            };
            reply.sound()
        };
        self.runtime.spawn(task).await.map_err(Failure::other)?
    }

    /// Whether a part of `page` is asked for with cookies.
    pub fn sends_cookies(&self, page: &Url, part: &Url) -> bool {
        let policy = self.shields.effective_for_url(page);
        policy.should_send_cookies(same_site(page, part))
    }

    /// Applies the rules every part of a page has to follow.
    pub fn check(&self, url: &mut Url, page: &Url, kind: &str) -> Result<(), Failure> {
        let policy = self.shields.effective_for_url(page);
        match url.scheme() {
            "data" => return Ok(()),
            "file" if page.scheme() == "file" => return Ok(()),
            "http"
                if (policy.should_upgrade_https(url)
                    || (page.scheme() == "https"
                        && policy.upgrade_https
                        && !crate::shields::is_local_host(url.host_str().unwrap_or_default())))
                    && upgrade_host_key(url).is_none_or(|k| {
                        !self
                            .no_upgrade_hosts
                            .lock()
                            .expect("no panics while held")
                            .contains(&k)
                    }) =>
            {
                let _ = url.set_scheme("https");
            }
            "http" | "https" => {}
            _ => return Err(Failure::NotAllowed),
        }
        if is_web(page)
            && self
                .shields
                .check_request(url, page, kind, same_site(page, url))
                .is_some()
        {
            self.notify_blocked();
            return Err(Failure::Blocked);
        }
        Ok(())
    }

    /// Loads something for a page. With `own`, the page's cookies go along, but
    /// not if the site sends us on to another one.
    pub async fn ask(
        &self,
        own: bool,
        request: Request,
        origin: Option<String>,
        reader: Option<&Reader>,
    ) -> Result<Reply, Failure> {
        let reply = self.start_asking(own, request, origin, reader);
        reply.await?.whole().await
    }

    /// Like `ask`, but doesn't wait for everything the answer says.
    pub async fn start_asking(
        &self,
        own: bool,
        request: Request,
        origin: Option<String>,
        reader: Option<&Reader>,
    ) -> Result<Begun, Failure> {
        if !own {
            return self.begin(&self.guest, request, origin, reader).await;
        }
        let reads = [Method::GET, Method::HEAD].contains(&request.method);
        let reply = self
            .begin(&self.own, request, origin.clone(), reader)
            .await?;
        let next = reply.headers().get(LOCATION);
        let next = next.filter(|_| reply.status().is_redirection());
        let Some(next) = next.and_then(|next| reply.url().join(next.to_str().ok()?).ok()) else {
            return Ok(reply);
        };
        if !reads || !is_web(&next) {
            return Err(Failure::NotAllowed);
        }
        let origin = origin.unwrap_or_else(|| origin_of(reply.url()));
        let reader = reader.map(|reader| Reader {
            known: false,
            ..reader.clone()
        });
        let request = Request::get(next);
        self.begin(&self.guest, request, Some(origin), reader.as_ref())
            .await
    }

    /// Starts loading something large for a page, from a place in it. The page's cookies only go
    /// to its own site.
    pub async fn stream(&self, url: &Url, page: &Url, from: u64) -> Result<Response, Failure> {
        let call = |client: &Client, url: Url| {
            let call = client.get(url).header(RANGE, format!("bytes={from}-"));
            // Places in a file only make sense if it isn't squeezed.
            call.header(ACCEPT_ENCODING, "identity")
        };
        let own = same_site(page, url);
        let client = if own { &self.own } else { &self.guest };
        let reply = call(client, url.clone()).send().await;
        let mut reply = reply.map_err(|error| describe(&error))?;
        if own && reply.status().is_redirection() {
            let next = reply.headers().get(LOCATION);
            let next = next.and_then(|next| reply.url().join(next.to_str().ok()?).ok());
            let next = next.filter(is_web).ok_or(Failure::NotAllowed)?;
            let again = call(&self.guest, next)
                .header(ORIGIN, origin_of(page))
                .send();
            reply = again.await.map_err(|error| describe(&error))?;
        }
        if !reply.status().is_success() {
            return Err(Failure::Status(reply.status().as_u16()));
        }
        Ok(reply)
    }

    async fn send(
        &self,
        client: &Client,
        request: Request,
        origin: Option<String>,
        reader: Option<&Reader>,
    ) -> Result<Reply, Failure> {
        let reply = self.begin(client, request, origin, reader);
        reply.await?.whole().await
    }

    /// Like `send`, but files that Crust can't show are saved instead.
    async fn send_page(
        self: &Arc<Self>,
        client: &Client,
        request: Request,
        origin: Option<String>,
        reader: &Reader,
    ) -> Result<Reply, Failure> {
        match self.begin(client, request, origin, Some(reader)).await? {
            Begun::Here(reply) => Ok(reply),
            Begun::Coming(reply, ..) if downloads::is_file(&reply) => {
                self.downloads.start(self, reply, None, false);
                Err(Failure::Saving)
            }
            coming => coming.whole().await,
        }
    }

    /// Saves something that a page mentions.
    pub fn save_file(self: &Arc<Self>, url: Url, page: Url, name: Option<String>, asks: bool) {
        let net = Arc::clone(self);
        self.start(async move {
            let own = same_site(&page, &url);
            let client = if own { &net.open } else { &net.guest };
            let reply = match net.begin(client, Request::get(url), None, None).await {
                Ok(Begun::Here(reply)) => {
                    let mut answer = http::Response::new(reply.body);
                    if let Some(Ok(kind)) = reply.kind.map(|kind| kind.parse()) {
                        answer.headers_mut().insert(CONTENT_TYPE, kind);
                    }
                    Response::from(answer)
                }
                Ok(Begun::Coming(reply, ..)) => reply,
                Err(error) => {
                    eprintln!("Couldn't save a file: {error}");
                    return;
                }
            };
            net.downloads.start(&net, reply, name, asks);
        });
    }

    /// Finds an answer that is still good without asking the site.
    pub async fn kept(&self, request: &Request, reader: &Reader) -> Option<Reply> {
        let cookies = reader.known.then(|| self.cookies.cookies(&request.url));
        let wish = self.cache.wish(request, reader, None, cookies.flatten())?;
        let kept = self.cache.find(&wish).await?;
        let good = Cache::is_good(&kept, &wish);
        good.then(|| kept.reply(request.url.clone()))
    }

    /// With a `reader`, what was kept from before can be the answer.
    async fn begin(
        &self,
        client: &Client,
        mut request: Request,
        origin: Option<String>,
        reader: Option<&Reader>,
    ) -> Result<Begun, Failure> {
        match request.url.scheme() {
            "data" => {
                let data = DataUrl::process(request.url.as_str());
                let data = data.map_err(|error| Failure::Other(format!("{error:?}")))?;
                let body = data.decode_to_vec();
                let (body, _) = body.map_err(|error| Failure::Other(format!("{error:?}")))?;
                let kind = data.mime_type().to_string();
                return Ok(Begun::Here(Reply::local(request.url, Some(kind), body)));
            }
            "file" => {
                let path = request.url.to_file_path();
                let path = path.map_err(|()| Failure::other("that isn't a file"))?;
                let body = fs::read(path).map_err(Failure::other)?;
                return Ok(Begun::Here(Reply::local(request.url, None, body)));
            }
            "http" | "https" => {}
            scheme => {
                let reason = format!("Crust can't open {scheme} addresses");
                return Err(Failure::Other(reason));
            }
        }
        let url = request.url.clone();
        let wish = reader.and_then(|reader| {
            let cookies = reader.known.then(|| self.cookies.cookies(&url)).flatten();
            self.cache
                .wish(&request, reader, origin.as_deref(), cookies)
        });
        let mut kept = None;
        if let Some(wish) = &wish {
            kept = self.cache.find(wish).await;
            if let Some(kept) = kept.take_if(|kept| Cache::is_good(kept, wish)) {
                return Ok(Begun::Here(kept.reply(url)));
            }
            if wish.is_only_kept() {
                return Err(Failure::other("Crust didn't keep it"));
            }
            kept = kept.filter(|kept| kept.ask(&mut request.headers));
        }
        let changes = ![Method::GET, Method::HEAD, Method::OPTIONS].contains(&request.method);
        let site = request.url.host_str().unwrap_or_default().to_owned();
        let turns = {
            let mut sites = self.sites.lock().expect("no panics while held");
            let turns = sites.entry(site);
            Arc::clone(turns.or_insert_with(|| Arc::new(Semaphore::new(PER_SITE))))
        };
        let turn = turns.acquire_owned().await.map_err(Failure::other)?;
        let mut call = client
            .request(request.method, request.url)
            .headers(request.headers);
        if let Some(origin) = origin {
            call = call.header(ORIGIN, origin);
        }
        call = match (request.body, request.content_type) {
            (Body::Empty, _) => call,
            (Body::Bytes(bytes), None) => call.body(bytes),
            (Body::Bytes(bytes), Some(kind)) => call.header(CONTENT_TYPE, kind).body(bytes),
            (Body::Form(_), Some(kind)) if kind.starts_with("multipart/") => {
                return Err(Failure::other("Crust can't upload files yet"));
            }
            (Body::Form(form), _) => call.form(&form),
        };
        let reply = call.send().await.map_err(|error| describe(&error))?;
        if let Some(mut kept) = kept
            && reply.status() == StatusCode::NOT_MODIFIED
        {
            self.cache.renew(&mut kept, reply.headers());
            return Ok(Begun::Here(kept.reply(url)));
        }
        if let Some(reader) = reader.filter(|_| changes && !reply.status().is_server_error()) {
            self.cache.changed(&url, &reader.site);
        }
        let (status, headers) = (reply.status(), reply.headers());
        let saving = wish.and_then(|wish| self.cache.saving(wish, status, reply.url(), headers));
        Ok(Begun::Coming(reply, turn, saving))
    }
}

/// The start of an answer.
pub enum Begun {
    Here(Reply),
    /// What it says is still on its way. The site gets fewer requests at once until it is there.
    Coming(Response, OwnedSemaphorePermit, Option<Box<Saving>>),
}

impl Begun {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::Here(reply) => reply.status,
            Self::Coming(reply, ..) => reply.status(),
        }
    }

    pub fn url(&self) -> &Url {
        match self {
            Self::Here(reply) => &reply.url,
            Self::Coming(reply, ..) => reply.url(),
        }
    }

    pub fn headers(&self) -> &HeaderMap {
        match self {
            Self::Here(reply) => &reply.headers,
            Self::Coming(reply, ..) => reply.headers(),
        }
    }

    pub async fn whole(self) -> Result<Reply, Failure> {
        match self {
            Self::Here(reply) => Ok(reply),
            Self::Coming(reply, _turn, saving) => {
                let reply = whole(reply).await?;
                if let Some(saving) = saving {
                    saving.whole(reply.body.clone());
                }
                Ok(reply)
            }
        }
    }
}

async fn whole(reply: Response) -> Result<Reply, Failure> {
    let (status, url) = (reply.status(), reply.url().clone());
    let headers = reply.headers().clone();
    let kind = headers.get(CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).map(str::to_owned);
    let body = reply.bytes().await.map_err(|error| describe(&error))?;
    Ok(Reply {
        url,
        kind,
        body,
        status,
        headers,
    })
}

/// The innermost reason, which is the one that says what went wrong.
pub fn describe(error: &reqwest::Error) -> Failure {
    let mut reason: &dyn std::error::Error = error;
    while let Some(deeper) = reason.source() {
        reason = deeper;
    }
    Failure::other(reason)
}

pub fn origin_of(page: &Url) -> String {
    page.origin().ascii_serialization()
}

pub fn is_html(kind: Option<&str>) -> bool {
    kind.is_none_or(|kind| kind.starts_with("text/html") || kind.starts_with("application/xhtml"))
}

pub fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Strict on purpose: `www.example.com` and `cdn.example.com` count as two sites.
pub fn same_site(a: &Url, b: &Url) -> bool {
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

/// Cached subresource response shared across duplicate requests within a single page.
#[derive(Clone)]
struct CachedPart {
    url: String,
    body: Bytes,
}

type PartSlot = Arc<tokio::sync::OnceCell<Result<CachedPart, String>>>;

/// Loads the pictures, styles and fonts of one page, or of Crust's own window.
pub struct Parts {
    pub net: Arc<Net>,
    pub page: Option<Url>,
    /// Who to tell when a picture or a style has arrived.
    pub postman: Option<Postman>,
    /// Per-page deduplication cache so repeated `<img src="...">` tags share one fetch.
    cache: Arc<Mutex<HashMap<Url, PartSlot>>>,
}

impl Parts {
    pub fn new(net: Arc<Net>, page: Option<Url>, postman: Option<Postman>) -> Self {
        Self {
            net,
            page,
            postman,
            cache: Arc::default(),
        }
    }
}

impl NetProvider for Parts {
    fn fetch(&self, doc_id: usize, mut request: Request, handler: Box<dyn NetHandler>) {
        let (net, page) = (Arc::clone(&self.net), self.page.clone());
        let (postman, caller) = (self.postman.clone(), self.postman.clone());
        let cache = Arc::clone(&self.cache);
        self.net.runtime.spawn(async move {
            let signal = request.signal.take();
            let address = request.url.to_string();
            let kind = guess_kind(&request.url);
            let cacheable = request.method == Method::GET
                && matches!(request.body, Body::Empty)
                && matches!(kind, "image" | "stylesheet");

            if cacheable {
                let (slot, first) = {
                    let mut map = cache.lock().expect("no panics while held");
                    if let Some(existing) = map.get(&request.url) {
                        (Arc::clone(existing), false)
                    } else {
                        let cell = Arc::new(tokio::sync::OnceCell::new());
                        map.insert(request.url.clone(), Arc::clone(&cell));
                        (cell, true)
                    }
                };

                let mut news = None;
                let cached = slot
                    .get_or_init(|| async {
                        let result = net.part(request, page.clone(), kind).await;
                        if let Some((postman, page)) = postman
                            .as_ref()
                            .filter(|_| kind != "font")
                            .zip(page.as_ref())
                        {
                            let msg = postman.news(&address, page, result.as_ref().ok(), true);
                            news = Some((postman.clone(), msg));
                        }
                        match result {
                            Ok(reply) => Ok(CachedPart {
                                url: reply.url.to_string(),
                                body: reply.body,
                            }),
                            Err(error) => Err(error.to_string()),
                        }
                    })
                    .await;

                if signal.is_some_and(|signal| signal.aborted()) {
                    handler.error(address.clone(), "stopped".to_owned());
                } else {
                    match cached {
                        Ok(part) => handler.bytes(part.url.clone(), part.body.clone()),
                        Err(error) => handler.error(address.clone(), error.clone()),
                    }
                }
                match &caller {
                    Some(page) => page.wake(),
                    None => net.waker.wake(doc_id),
                }
                if first && let Some((postman, msg)) = news {
                    postman.say(msg);
                } else if kind == "stylesheet"
                    && let Some(postman) = &postman
                {
                    // Another link to the same styles wants to hear about them too.
                    postman.say(Postman::styles(&address, cached.is_ok()));
                }
                return;
            }

            let result = net.part(request, page.clone(), kind).await;
            let postman = postman.filter(|_| kind != "font").zip(page);
            let news = postman.map(|(postman, page)| {
                let news = postman.news(&address, &page, result.as_ref().ok(), true);
                (postman, news)
            });
            if signal.is_some_and(|signal| signal.aborted()) {
                handler.error(address.clone(), "stopped".to_owned());
            } else {
                match result {
                    Ok(reply) => handler.bytes(reply.url.to_string(), reply.body),
                    Err(error) => handler.error(address.clone(), error.to_string()),
                }
            }
            match &caller {
                Some(page) => page.wake(),
                None => net.waker.wake(doc_id),
            }
            // Scripts hear about it last, so that they find it on the page.
            if let Some((postman, news)) = news {
                postman.say(news);
            }
        });
    }
}

/// A script that arrived.
pub enum Code {
    Text(String),
    Parsed(Box<ParsedScript>),
}

/// Smaller scripts are read faster than another thread wakes up. This is their size in bytes.
pub const READ_APART: usize = 10_000;
/// Only reserved, not used up. Scripts can be nested deeply.
const READING_STACK: usize = 256 << 20;

type Work = Box<dyn FnOnce() + Send>;

/// The threads that read scripts, for all pages together. Pages can have more large scripts than
/// the computer has processors.
static READERS: LazyLock<mpsc::Sender<Work>> = LazyLock::new(|| {
    let (sender, receiver) = mpsc::channel::<Work>();
    let receiver = Arc::new(Mutex::new(receiver));
    let processors = thread::available_parallelism().map_or(2, usize::from);
    for _ in 0..(processors / 2).clamp(1, 4) {
        let receiver = Arc::clone(&receiver);
        let thread = thread::Builder::new().name("read scripts".into());
        let read = move || {
            loop {
                let work = receiver
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .recv();
                let Ok(work) = work else { break };
                work();
            }
        };
        // This only fails when Windows is out of memory.
        let _ = thread.stack_size(READING_STACK).spawn(read);
    }
    sender
});

impl Code {
    /// Reads a script on another thread if it's a large one, and gives it to `done`.
    pub fn read(text: String, done: impl FnOnce(Self) + Send + 'static) {
        if text.len() < READ_APART {
            return done(Self::Text(text));
        }
        if let Some(done) = ahead::claim(&text, Box::new(done)) {
            Self::read_now(Arc::new(text), done);
        }
    }

    /// Reads a script on another thread.
    pub fn read_now(text: Arc<String>, done: impl FnOnce(Self) + Send + 'static) {
        let read = move || {
            media::look_ahead(&text);
            let parsed = catch_unwind(AssertUnwindSafe(|| ParsedScript::parse(&text)));
            done(match parsed {
                Ok(Some(parsed)) => Self::Parsed(Box::new(parsed)),
                // Reading it again on the page's thread tells what's wrong.
                _ => Self::Text(Arc::unwrap_or_clone(text)),
            });
        };
        if let Err(mpsc::SendError(read)) = READERS.send(Box::new(read)) {
            read();
        }
    }
}

/// The scripts that a page names. They load all at once, but have to run in order.
#[derive(Default)]
pub struct Arrivals(Mutex<HashMap<Url, Arrival>>);

enum Arrival {
    Loading,
    Failed,
    Here(Code),
}

impl Arrivals {
    /// Says whether it wasn't expected before.
    pub fn expect(&self, url: &Url) -> bool {
        // A fast response may already be here when a second tag names the same URL.
        if let std::collections::hash_map::Entry::Vacant(slot) = self.lock().entry(url.clone()) {
            slot.insert(Arrival::Loading);
            true
        } else {
            false
        }
    }

    pub fn is_loading(&self, url: &Url) -> bool {
        matches!(self.lock().get(url), Some(Arrival::Loading))
    }

    /// `done` hears when it can run.
    pub fn arrive(
        self: Arc<Self>,
        url: Url,
        text: Option<String>,
        is_module: bool,
        done: impl FnOnce() + Send + 'static,
    ) {
        let come = move |arrival| {
            self.lock().insert(url, arrival);
            done();
        };
        match text {
            None => come(Arrival::Failed),
            Some(text) if is_module => come(Arrival::Here(Code::Text(text))),
            Some(text) => Code::read(text, |code| come(Arrival::Here(code))),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Url, Arrival>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Gives a page's scripts the other scripts and data they ask for.
pub struct Scripts {
    pub net: Arc<Net>,
    pub page: Url,
    /// Scripts the page names, loaded ahead of time.
    pub ready: Arc<Arrivals>,
    /// Short names for modules.
    pub names: HashMap<String, Url>,
    /// The script that runs now.
    pub current: RefCell<String>,
}

impl Scripts {
    /// Where a module really is, if `url` is what the engine made of a short name.
    fn named(&self, url: &Url) -> Option<&Url> {
        let address = url.as_str();
        let matches = |name: &str| {
            let rest = address.strip_suffix(name);
            address == name || rest.is_some_and(|rest| rest.ends_with('/'))
        };
        let mut names = self.names.iter();
        names
            .find(|(name, to)| matches(name) && *to != url)
            .map(|(_, to)| to)
    }

    /// Answers questions from `web/` that can't wait for a message.
    fn answer(&self, question: &Url) -> String {
        let mut values = question.query_pairs().map(|(_, value)| value.into_owned());
        let cookies = &self.net.cookies;
        let allow_cookies = self
            .net
            .shields
            .effective_for_url(&self.page)
            .should_allow_script_cookies();
        match (question.path(), values.next()) {
            ("cookie", None) => {
                if allow_cookies {
                    cookies.for_scripts(&self.page)
                } else {
                    String::new()
                }
            }
            ("cookie", Some(text)) => {
                if allow_cookies {
                    cookies.set_by_script(&text, &self.page);
                }
                String::new()
            }
            ("current", _) => self.current.borrow().clone(),
            ("random", _) => {
                let mut random = [0; 256];
                getrandom::fill(&mut random).expect("Windows has random numbers");
                latin1(&random)
            }
            _ => String::new(),
        }
    }
}

/// A module that only passes on another one, so both names give the same module.
fn stand_in(to: &Url, code: &str) -> String {
    let default = code.contains("export default") || code.contains("as default");
    let mut module = format!("export * from {:?};", to.as_str());
    if default {
        module += &format!("export {{ default }} from {:?};", to.as_str());
    }
    module
}

impl ScriptFetcher for Scripts {
    fn parsed(&self, url: &Url) -> Option<ParsedScript> {
        let mut ready = self.ready.lock();
        match ready.remove(url)? {
            Arrival::Here(Code::Parsed(script)) => {
                if url.scheme() != "about" {
                    self.current.replace(url.to_string());
                }
                Some(*script)
            }
            other => {
                ready.insert(url.clone(), other);
                None
            }
        }
    }

    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        if url.scheme() == "crust-bridge" {
            return Ok(self.answer(url));
        }
        // Scripts can be big, and each one runs only once.
        let ready = self.ready.lock().remove(url);
        match ready {
            Some(Arrival::Here(Code::Text(code))) => {
                self.current.replace(url.to_string());
                return Ok(code);
            }
            Some(Arrival::Failed) => {
                return Err(FetchError::Io(io::ErrorKind::NotFound.into()));
            }
            Some(Arrival::Loading | Arrival::Here(Code::Parsed(_))) | None => {}
        }
        if let Some(to) = self.named(url) {
            return Ok(stand_in(to, &self.fetch(to)?));
        }
        if !is_web(url) {
            return DefaultScriptFetcher.fetch(url);
        }
        let (sender, receiver) = mpsc::channel();
        let (net, page, wanted) = (Arc::clone(&self.net), self.page.clone(), url.clone());
        self.net.runtime.spawn(async move {
            let _ = sender.send(net.module(wanted, &page).await);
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
    use serde_json::json;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn duplicate_script_tags_preserve_finished_arrivals() {
        let arrivals = Arc::new(Arrivals::default());
        for text in [Some("var answer = 42;".to_string()), None] {
            let address = url(if text.is_some() {
                "https://example.org/ok.js"
            } else {
                "https://example.org/missing.js"
            });
            assert!(arrivals.expect(&address));
            assert!(!arrivals.expect(&address));
            assert!(arrivals.is_loading(&address));
            Arc::clone(&arrivals).arrive(address.clone(), text.clone(), false, || {});
            assert!(!arrivals.expect(&address));
            assert!(!arrivals.is_loading(&address));
            match arrivals.lock().remove(&address) {
                Some(Arrival::Here(Code::Text(code))) => assert_eq!(Some(code), text),
                Some(Arrival::Failed) => assert!(text.is_none()),
                _ => panic!("lost script response"),
            }
        }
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

    struct Asleep;

    impl NetWaker for Asleep {
        fn wake(&self, _: usize) {}
    }

    /// A site on this computer. It notes each request, and says that /old has never changed.
    fn site(asked: Arc<Mutex<Vec<String>>>) -> Url {
        use std::io::{BufRead, BufReader, Write};
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let home = url(&format!("http://{}/", door.local_addr().unwrap()));
        std::thread::spawn(move || {
            for line in door.incoming() {
                let mut line = line.unwrap();
                let words = BufReader::new(&line).lines().map(Result::unwrap);
                let words: Vec<_> = words.take_while(|word| !word.is_empty()).collect();
                let path = words[0].split(' ').nth(1).unwrap().to_owned();
                let asks = words.iter().any(|word| word == "if-none-match: \"1\"");
                let mut asked = asked.lock().unwrap();
                asked.push(format!("{path}{}", if asks { "?" } else { "" }));
                let count = asked.len();
                drop(asked);
                let rules = match &*path {
                    "/good" => "cache-control: max-age=1000",
                    "/old" => "etag: \"1\"",
                    "/never" => "cache-control: no-store, max-age=1000",
                    "/theirs" => "cache-control: max-age=1000\r\nvary: x-mine",
                    _ => "x-nothing: 1",
                };
                let reply = if asks {
                    format!("HTTP/1.1 304 Same\r\n{rules}\r\nconnection: close\r\n\r\n")
                } else {
                    let body = format!("answer {count}");
                    let length = body.len();
                    format!(
                        "HTTP/1.1 200 OK\r\n{rules}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
                    )
                };
                line.write_all(reply.as_bytes()).unwrap();
            }
        });
        home
    }

    #[test]
    fn nothing_is_loaded_twice_without_need() {
        let _ = rustls_graviola::default_provider().install_default();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _inside = runtime.enter();
        let name = format!("crust-net-cache-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let store = Arc::new(crate::settings::Store::open(None));
        let new = |folder: Option<&Path>| {
            Net::new(
                runtime.handle().clone(),
                Arc::new(Asleep),
                Arc::new(Shields::open(None, None)),
                Arc::new(Downloads::new(Arc::clone(&store), false)),
                folder,
            )
        };
        let net = new(Some(&folder));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let home = site(Arc::clone(&asked));
        let get = |net: &Arc<Net>, path: &str, page: &str, mine: &str, mode: &str| {
            let request = json!({
                "url": home.join(path).unwrap(), "method": "GET", "headers": [["x-mine", mine]],
                "body": null, "cookies": true, "cache": mode,
            });
            let page = if page.is_empty() {
                home.clone()
            } else {
                url(page)
            };
            let reply = runtime.block_on(async {
                let reply = net.fetch(serde_json::from_value(request).unwrap(), &page);
                reply.await?.whole().await
            });
            // Files are written on the side.
            std::thread::sleep(Duration::from_millis(150));
            reply.map(|reply| reply.text()).unwrap_or_default()
        };
        let said = |path: &str, mode: &str| get(&net, path, "", "", mode);

        assert_eq!(said("/good", "only-if-cached"), "");
        assert_eq!(said("/good", "default"), "answer 1");
        assert_eq!(said("/good", "default"), "answer 1");
        assert_eq!(said("/good#part", "only-if-cached"), "answer 1");
        assert_eq!(said("/good", "no-store"), "answer 2");
        assert_eq!(said("/good", "default"), "answer 1");
        assert_eq!(said("/good", "reload"), "answer 3");
        assert_eq!(said("/good", "default"), "answer 3");

        assert_eq!(said("/old", "default"), "answer 4");
        assert_eq!(said("/old", "default"), "answer 4");
        assert_eq!(said("/old", "force-cache"), "answer 4");
        assert_eq!(asked.lock().unwrap().split_off(3), ["/old", "/old?"]);

        asked.lock().unwrap().clear();
        assert_eq!(said("/never", "default"), "answer 1");
        assert_eq!(said("/never", "default"), "answer 2");
        assert_eq!(said("/other", "default"), "answer 3");
        assert_eq!(said("/other", "force-cache"), "answer 4");

        assert_eq!(get(&net, "/theirs", "", "a", "default"), "answer 5");
        assert_eq!(get(&net, "/theirs", "", "a", "default"), "answer 5");
        assert_eq!(get(&net, "/theirs", "", "b", "default"), "answer 6");

        // After a reload with Shift, and when browsing data is cleared, everything comes anew.
        net.cache.load_anew(&home);
        assert_eq!(said("/good", "default"), "answer 7");
        net.forget_sites();
        assert_eq!(said("/good", "only-if-cached"), "");

        // Another browser with the same folder has it, a private one never does.
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(said("/good", "default"), "answer 8");
        assert_eq!(
            get(&new(Some(&folder)), "/good", "", "", "default"),
            "answer 8"
        );
        let private = new(None);
        assert_eq!(get(&private, "/good", "", "", "default"), "answer 9");
        assert_eq!(get(&private, "/good", "", "", "default"), "answer 10");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn sites_cannot_tell_what_others_loaded() {
        let page = url("https://a.test/x");
        let request = Request::get(url("https://cdn.test/font"));
        let folder = std::env::temp_dir().join(format!("crust-apart-{}", std::process::id()));
        let cache = Cache::new(Some(folder.clone()));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let wish = |page: &Url, known| {
                let reader = Reader::new(page, known);
                cache.wish(&request, &reader, None, None).unwrap()
            };
            let mut headers = HeaderMap::new();
            headers.insert("cache-control", "max-age=1000".parse().unwrap());
            let ok = StatusCode::OK;
            let saving = cache.saving(wish(&page, false), ok, &request.url, &headers);
            saving.unwrap().whole("letters".into());
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(cache.find(&wish(&page, false)).await.is_some());
            assert!(cache.find(&wish(&page, true)).await.is_none());
            assert!(
                cache
                    .find(&wish(&url("https://b.test/"), false))
                    .await
                    .is_none()
            );
        });
        let _ = std::fs::remove_dir_all(folder);
    }
}
