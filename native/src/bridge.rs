//! Carries messages between a page's scripts and the rest of Crust.

use crate::asks::{Asked, Sent, for_scripts};
use crate::net::Net;
use crate::worker::{Job, Worker};
use blitz_traits::net::{Request, Url};
use image::ImageReader;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::task::Waker;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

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
    /// Load a script that another script added.
    Script { id: u64, url: Url },
    /// Load a picture that isn't on the page yet.
    Picture { url: Url },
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
    /// Code to run, for the request with this number.
    Run { id: u64, code: String },
}

/// Puts mail in a page's box and wakes the page up.
#[derive(Clone)]
pub struct Postman {
    letters: UnboundedSender<Mail>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl Postman {
    pub fn say(&self, message: Value) {
        self.send(Mail::Say(message));
    }

    /// Says that a picture or a style is here, or that it can't be loaded.
    pub fn arrived(&self, address: &str, body: Option<&[u8]>) {
        let (width, height) = body.map_or((0, 0), |body| picture_size(body, address));
        let ok = body.is_some();
        self.say(json!({ "arrived": address, "ok": ok, "width": width, "height": height }));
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
    workers: HashMap<u64, Worker>,
}

impl Mailbox {
    pub fn new() -> Self {
        let (sender, letters) = unbounded_channel();
        let postman = Postman {
            letters: sender,
            waker: Arc::default(),
        };
        Self {
            postman,
            letters,
            sockets: HashMap::new(),
            workers: HashMap::new(),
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
            Wish::Script { id, url } => self.script(net, page, id, url),
            Wish::Picture { url } => self.picture(net, page, url),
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
                let worker = Worker::start(job, Arc::clone(net), self.postman.clone());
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

    fn fetch(&self, net: &Arc<Net>, page: &Url, id: u64, asked: Asked) {
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            let mut answer = match net.fetch(asked, &page).await {
                Ok(reply) => for_scripts(&reply, &page),
                Err(error) => json!({ "error": error.to_string() }),
            };
            answer["id"] = id.into();
            postman.say(answer);
        });
    }

    fn script(&self, net: &Arc<Net>, page: &Url, id: u64, url: Url) {
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            match net.script(url, &page).await {
                Ok(code) => postman.send(Mail::Run { id, code }),
                Err(error) => postman.say(json!({ "id": id, "error": error.to_string() })),
            }
        });
    }

    fn picture(&self, net: &Arc<Net>, page: &Url, url: Url) {
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            let reply = net
                .part(Request::get(url.clone()), Some(page), "image")
                .await;
            postman.arrived(url.as_str(), reply.ok().map(|reply| reply.body).as_deref());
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
fn picture_size(body: &[u8], url: &str) -> (u32, u32) {
    let reader = ImageReader::new(Cursor::new(body)).with_guessed_format();
    let size = reader.ok().and_then(|reader| reader.into_dimensions().ok());
    // Drawings have no pixels. This is the size they get without another one.
    let drawing = url.contains(".svg") || url.starts_with("data:image/svg");
    size.unwrap_or(if drawing { (300, 150) } else { (0, 0) })
}
