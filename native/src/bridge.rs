//! Carries messages between a page's scripts and the rest of Crust.

use crate::asks::{Asked, Sent, for_scripts};
use crate::net::Net;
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
        }
    }

    pub fn wake_with(&self, waker: &Waker) {
        *self.postman.waker.lock().expect("no panics while held") = Some(waker.clone());
    }

    pub fn next(&mut self) -> Option<Mail> {
        self.letters.try_recv().ok()
    }

    pub fn fetch(&self, net: &Arc<Net>, page: &Url, id: u64, asked: Asked) {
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

    pub fn script(&self, net: &Arc<Net>, page: &Url, id: u64, url: Url) {
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            match net.script(url, &page).await {
                Ok(code) => postman.send(Mail::Run { id, code }),
                Err(error) => postman.say(json!({ "id": id, "error": error.to_string() })),
            }
        });
    }

    pub fn picture(&self, net: &Arc<Net>, page: &Url, url: Url) {
        let (net, page, postman) = (Arc::clone(net), page.clone(), self.postman.clone());
        net.clone().start(async move {
            let reply = net
                .part(Request::get(url.clone()), Some(page), "image")
                .await;
            postman.arrived(url.as_str(), reply.ok().map(|reply| reply.body).as_deref());
        });
    }

    pub fn socket(
        &mut self,
        net: &Arc<Net>,
        page: &Url,
        id: u64,
        url: Url,
        protocols: Vec<String>,
    ) {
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

    pub fn send(&self, id: u64, what: Sent) {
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
