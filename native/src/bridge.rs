//! Carries messages between a page's scripts and the rest of Crust.

use crate::asks::{Asked, Sent, add_body, for_scripts, head_for_scripts, lets_in};
use crate::canvas::pictures::{self, Album, Loose};
use crate::media;
use crate::net::{Begun, Code, Failure, Net, Reply, describe, origin_of};
use crate::worker::{Job, Worker};
use blitz_dom::FontContext;
use blitz_traits::net::{Request, Url};
use boa_engine::object::builtins::AlignedVec;
use image::ImageReader;
use reqwest::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::task::Waker;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

/// What scripts can ask for. `web/` has the other half.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Wish {
    /// Keep what `localStorage` holds.
    Store { items: HashMap<String, String> },
    /// Go to another page.
    Open {
        url: Url,
        #[serde(default)]
        beside: bool,
        #[serde(default)]
        replace: bool,
        /// A filled in form to send along.
        form: Option<String>,
    },
    /// Save a file that the page made.
    Keep { name: String, url: Url },
    /// Give an element the whole window, or give it back.
    Fullscreen { on: bool },
    /// Go back or forward.
    Step { by: isize },
    /// The page shows something else now, without loading.
    Moved { url: Url, push: bool },
    /// Load data for `fetch`.
    Fetch {
        id: u64,
        #[serde(flatten)]
        asked: Asked,
    },
    /// The page doesn't want the rest of what it asked for.
    StopFetch { id: u64 },
    /// Load a script that another script added.
    Script { id: u64, url: Url },
    /// Play a file.
    Media { room: u64, player: u64, url: Url },
    /// Load a picture that isn't on the page yet.
    Picture {
        url: Url,
        /// Ask its site whether scripts may read it.
        #[serde(default)]
        asks: bool,
    },
    /// Open a `WebSocket`.
    Socket {
        id: u64,
        url: Url,
        protocols: Vec<String>,
    },
    Send {
        id: u64,
        #[serde(flatten)]
        what: Sent,
    },
    /// Start a worker.
    Worker {
        id: u64,
        url: Url,
        name: String,
        module: bool,
        code: Option<String>,
    },
    /// A message for a worker, or from one.
    Post { id: u64, data: String },
    /// A script in a worker threw an error.
    Failed { message: String },
    /// A worker is done.
    End { id: u64 },
}

/// Something for a page's scripts.
pub enum Mail {
    /// A message for the code in `web/`.
    Say(Value),
    /// A stream chunk ready for the script engine to own as an ArrayBuffer.
    Piece { id: u64, bytes: AlignedVec<u8> },
    /// Code to run, for the request with this number.
    Run { id: u64, code: Code },
}

/// Puts mail in a page's box and wakes the page up.
#[derive(Clone)]
pub struct Postman {
    letters: UnboundedSender<Mail>,
    waker: Arc<Mutex<Option<Waker>>>,
    pub album: Arc<Album>,
}

impl Postman {
    /// For things that no page has to hear about.
    pub fn nobody() -> Self {
        Self {
            letters: unbounded_channel().0,
            waker: Arc::default(),
            album: Arc::new(Album::new()),
        }
    }

    pub fn say(&self, message: Value) {
        self.send(Mail::Say(message));
    }

    /// Tells scripts that a picture or a style is here, or that it can't be loaded. The ones
    /// that are `shown` are on the page. The others are kept for scripts.
    pub fn news(&self, address: &str, page: &Url, reply: Option<&Reply>, shown: bool) -> Value {
        let (width, height) = reply.map_or((0, 0), picture_size);
        // Only pictures have a size. Everything else is fine if it's here.
        let is_picture = !shown || reply.is_some_and(Reply::is_picture);
        let ok = reply.is_some() && (width > 0 || !is_picture);
        if let (true, Some(reply)) = (width > 0, reply) {
            let body = (!shown).then(|| reply.body.as_ref().into());
            let own = reply.url.origin() == page.origin() || reply.url.scheme() == "data";
            let open = lets_in(&reply.headers, &origin_of(page));
            pictures::keep(self.album.0, address, Loose { body, own, open });
        }
        json!({ "arrived": address, "ok": ok, "width": width, "height": height })
    }

    /// What `news` says about styles that were here already.
    pub fn styles(address: &str, ok: bool) -> Value {
        json!({ "arrived": address, "ok": ok, "width": 0, "height": 0 })
    }

    pub fn send(&self, mail: Mail) {
        // This only fails if the page is gone.
        let _ = self.letters.send(mail);
        self.wake();
    }

    pub fn wake(&self) {
        let waker = self.waker.lock().expect("no panics while held");
        if let Some(waker) = waker.as_ref() {
            waker.wake_by_ref();
        }
    }
}

pub struct Mailbox {
    pub postman: Postman,
    letters: UnboundedReceiver<Mail>,
    sockets: HashMap<u64, UnboundedSender<Sent>>,
    /// Stops what `fetch` loads.
    fetches: HashMap<u64, oneshot::Sender<()>>,
    workers: HashMap<u64, Worker>,
    fonts: FontContext,
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        media::leave(self.postman.album.0);
    }
}

impl Mailbox {
    pub fn new(fonts: FontContext) -> Self {
        let (sender, letters) = unbounded_channel();
        let postman = Postman {
            letters: sender,
            waker: Arc::default(),
            album: Arc::new(Album::new()),
        };
        media::enter(postman.album.0, postman.clone());
        Self {
            postman,
            letters,
            sockets: HashMap::new(),
            fetches: HashMap::new(),
            workers: HashMap::new(),
            fonts,
        }
    }

    pub fn wake_with(&self, waker: &Waker) {
        *self.postman.waker.lock().expect("no panics while held") = Some(waker.clone());
    }

    pub fn next(&mut self) -> Option<Mail> {
        self.letters.try_recv().ok()
    }

    /// Does what pages and workers have in common. Returns the wish if it's something else.
    pub fn handle(&mut self, net: &Arc<Net>, page: &Url, wish: Wish) -> Option<Wish> {
        match wish {
            Wish::Fetch { id, asked } => self.fetch(net, page, id, asked),
            Wish::StopFetch { id } => {
                if let Some(stop) = self.fetches.remove(&id) {
                    // It may be over already.
                    let _ = stop.send(());
                }
            }
            Wish::Script { id, url } => self.script(net, page, id, url),
            Wish::Media { room, player, url } => {
                let net = Arc::clone(net);
                net.start(media::load(
                    Arc::clone(&net),
                    page.clone(),
                    room,
                    player,
                    url,
                ));
            }
            Wish::Picture { url, asks } => self.picture(net, page, url, asks),
            Wish::Socket { id, url, protocols } => self.socket(net, page, id, url, protocols),
            Wish::Send { id, what } => self.send(id, what),
            Wish::Worker {
                id,
                url,
                name,
                module,
                code,
            } => {
                // The page can pretend to be elsewhere with `<base>`, but only Crust knows.
                let own = url.origin() == page.origin() || url.scheme() == "data";
                if !own && code.is_none() {
                    let error = "A worker has to come from the same site";
                    self.postman.say(json!({ "id": id, "error": error }));
                    return None;
                }
                let url = if own { url } else { page.clone() };
                let job = Job {
                    id,
                    url,
                    name,
                    module,
                    code,
                };
                let worker = Worker::start(
                    job,
                    Arc::clone(net),
                    self.postman.clone(),
                    self.fonts.clone(),
                );
                self.workers.insert(id, worker);
            }
            // A worker's own page or worker has the number 0.
            Wish::Post { id, data } if id != 0 => {
                if let Some(worker) = self.workers.get(&id) {
                    worker.post(&data);
                }
            }
            Wish::End { id } if id != 0 => {
                self.workers.remove(&id);
            }
            other => return Some(other),
        }
        None
    }

    fn fetch(&mut self, net: &Arc<Net>, page: &Url, id: u64, asked: Asked) {
        let (stop, stopped) = oneshot::channel();
        self.fetches.retain(|_, stop| !stop.is_closed());
        self.fetches.insert(id, stop);
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            media::trace_fetch(postman.album.0, id, format_args!("start"));
            tokio::select! {
                () = load(&net, &page, &postman, id, asked) => {}
                // What a page asks for on its way out still goes out.
                Ok(()) = stopped => media::trace_fetch(postman.album.0, id, format_args!("cancelled"))
            }
        });
    }

    fn script(&self, net: &Arc<Net>, page: &Url, id: u64, url: Url) {
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            match net.script(url, &page).await {
                Ok(code) => Code::read(code, move |code| postman.send(Mail::Run { id, code })),
                Err(error) => postman.say(json!({ "id": id, "error": error.to_string() })),
            }
        });
    }

    fn picture(&self, net: &Arc<Net>, page: &Url, url: Url, asks: bool) {
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            let request = Request::get(url.clone());
            let origin = asks.then(|| origin_of(&page));
            let reply = net.part_for(request, Some(page.clone()), "image", origin);
            let reply = reply.await.ok().filter(|reply| {
                let own = reply.url.origin() == page.origin() || reply.url.scheme() == "data";
                !asks || own || lets_in(&reply.headers, &origin_of(&page))
            });
            let address = if asks {
                format!("asks {url}")
            } else {
                url.into()
            };
            postman.say(postman.news(&address, &page, reply.as_ref(), false));
        });
    }

    fn socket(&mut self, net: &Arc<Net>, page: &Url, id: u64, url: Url, protocols: Vec<String>) {
        let (sender, orders) = unbounded_channel();
        self.sockets.retain(|_, socket| !socket.is_closed());
        self.sockets.insert(id, sender);
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            net.socket(url, protocols, &page, orders, |mut news| {
                news["id"] = id.into();
                postman.say(news);
            })
            .await;
        });
    }

    fn send(&self, id: u64, what: Sent) {
        if let Some(socket) = self.sockets.get(&id) {
            // A socket that just closed says so itself.
            let _ = socket.send(what);
        }
    }
}

/// A picture's own size, or zero if it isn't a picture.
fn picture_size(reply: &Reply) -> (u32, u32) {
    let reader = ImageReader::new(Cursor::new(&reply.body)).with_guessed_format();
    let size = reader.ok().and_then(|reader| reader.into_dimensions().ok());
    // Drawings have no pixels. This is the size they get without another one.
    let url = reply.url.as_str();
    let drawing = url.contains(".svg") || url.starts_with("data:image/svg");
    let drawing = drawing || reply.kind.as_ref().is_some_and(|kind| kind.contains("svg"));
    let size = size.or_else(|| drawing.then(|| pictures::size_of_drawing(&reply.body))?);
    size.unwrap_or_default()
}

/// How long an answer that is on its way may take to be given to the page in one piece, and how
/// long pieces that follow each other closely are collected.
const AT_ONCE: Duration = Duration::from_millis(10);
const CLOSELY: Duration = Duration::from_millis(3);
/// Pieces don't get much longer than this.
const PIECE: usize = 256 * 1024;

/// Loads something for `fetch`. Scripts get what is there while the rest is on its way.
async fn load(net: &Net, page: &Url, postman: &Postman, id: u64, asked: Asked) {
    let say = |mut message: Value| {
        message["id"] = id.into();
        postman.say(message);
    };
    let failed = |error: &Failure| {
        let blocked = matches!(error, Failure::Blocked);
        media::trace_fetch(
            postman.album.0,
            id,
            format_args!("failed blocked={blocked}"),
        );
        json!({ "error": error.to_string(), "blocked": blocked })
    };
    let (mut reply, _turn, mut saving) = match net.fetch(asked, page).await {
        Ok(Begun::Here(reply)) => {
            media::trace_fetch(
                postman.album.0,
                id,
                format_args!(
                    "whole status={} bytes={}",
                    reply.status.as_u16(),
                    reply.body.len()
                ),
            );
            return say(for_scripts(&reply, page));
        }
        Ok(Begun::Coming(reply, turn, saving)) => (reply, turn, saving),
        Err(error) => return say(failed(&error)),
    };
    media::trace_fetch(
        postman.album.0,
        id,
        format_args!("headers status={}", reply.status().as_u16()),
    );
    let mut answer = head_for_scripts(reply.status(), reply.url(), reply.headers(), page);
    let mut piece = Vec::new();
    match collect(&mut reply, &mut piece, AT_ONCE).await {
        Ok(true) => {
            media::trace_fetch(
                postman.album.0,
                id,
                format_args!("whole bytes={}", piece.len()),
            );
            add_body(&mut answer, &piece);
            if let Some(saving) = saving {
                saving.whole(piece.into());
            }
            return say(answer);
        }
        Ok(false) => {}
        Err(error) => return say(failed(&error)),
    }
    answer["coming"] = true.into();
    say(answer);
    loop {
        if !piece.is_empty() {
            if let Some(saving) = &mut saving {
                saving.add(&piece);
            }
            media::trace_fetch(
                postman.album.0,
                id,
                format_args!("piece bytes={}", piece.len()),
            );
            postman.send(Mail::Piece {
                id,
                bytes: AlignedVec::from_slice(64, &piece),
            });
            piece.clear();
        }
        match reply.chunk().await {
            Ok(Some(chunk)) => piece.extend_from_slice(&chunk),
            Ok(None) => {
                if let Some(saving) = saving {
                    saving.end();
                }
                media::trace_fetch(postman.album.0, id, format_args!("end"));
                return say(json!({ "end": true }));
            }
            Err(error) => return say(failed(&describe(&error))),
        }
        if let Err(error) = collect(&mut reply, &mut piece, CLOSELY).await {
            return say(failed(&error));
        }
    }
}

/// Adds what arrives until then. Says whether that was all.
async fn collect(reply: &mut Response, to: &mut Vec<u8>, time: Duration) -> Result<bool, Failure> {
    let until = tokio::time::Instant::now() + time;
    while to.len() < PIECE {
        match tokio::time::timeout_at(until, reply.chunk()).await {
            Ok(Ok(Some(chunk))) => to.extend_from_slice(&chunk),
            Ok(Ok(None)) => return Ok(true),
            Ok(Err(error)) => return Err(describe(&error)),
            Err(_) => return Ok(false),
        }
    }
    Ok(false)
}
