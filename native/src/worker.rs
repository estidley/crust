//! Runs the scripts that pages start in the background, each on a thread of its own.

use crate::bridge::{Mailbox, Postman, Wish};
use crate::net::{Arrivals, Net, Parts, Scripts};
use crate::page::{deliver, json_for_js, new_deliver_token, prepare_worker};
use blitz_dom::{Document, DocumentConfig, FontContext};
use blitz_traits::net::Url;
use blitz_vibey_script::ScriptDocument;
use serde_json::json;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Wake, Waker};
use std::thread::{self, Thread};
use tokio::runtime::Handle;

/// Scripts may call each other deeply.
const STACK: usize = 64 << 20;
/// Workers are there for long work, so they get far more than a page.
const MOST_LOOPS: u64 = 1 << 40;
/// How much a worker may allocate before it collects its garbage when it has nothing to do.
const IDLE_GARBAGE: usize = 1 << 20;

/// What a page asks for.
pub struct Job {
    pub id: u64,
    pub url: Url,
    pub name: String,
    pub module: bool,
    /// The script itself, if the page made it.
    pub code: Option<String>,
}

/// The page's side of a worker. Letting go of it ends the worker.
pub struct Worker {
    postman: Postman,
    ended: Arc<AtomicBool>,
}

struct Wakes(Thread);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

impl Worker {
    /// `page` gets what the worker says.
    pub fn start(job: Job, net: Arc<Net>, page: Postman, fonts: FontContext) -> Self {
        let mailbox = Mailbox::new(fonts.clone());
        let postman = mailbox.postman.clone();
        let ended = Arc::new(AtomicBool::new(false));
        let over = Arc::clone(&ended);
        let runtime = Handle::current();
        let (id, complain) = (job.id, page.clone());
        let started = thread::Builder::new()
            .name("worker".into())
            .stack_size(STACK)
            .spawn(move || {
                let _inside = runtime.enter();
                if let Err(error) = run(job, &net, mailbox, &page, &over, fonts) {
                    page.say(json!({ "id": id, "error": error }));
                }
            });
        if started.is_err() {
            complain.say(json!({ "id": id, "error": "Windows can't start another thread" }));
        }
        Self { postman, ended }
    }

    pub fn post(&self, data: &str) {
        self.postman.say(json!({ "id": 0, "post": data }));
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
        self.postman.wake();
    }
}

fn run(
    job: Job,
    net: &Arc<Net>,
    mut mailbox: Mailbox,
    page: &Postman,
    ended: &AtomicBool,
    fonts: FontContext,
) -> Result<(), String> {
    let Job {
        id,
        mut url,
        name,
        module,
        code,
    } = job;
    let web = matches!(url.scheme(), "http" | "https");
    let site = web.then(|| url.origin().ascii_serialization());
    let ready = Arc::new(Arrivals::default());
    let code = match code {
        Some(code) if module => {
            // Its own name, so that the page's address doesn't stand for two things.
            url.set_fragment(Some("worker"));
            Arc::clone(&ready).arrive(url.clone(), Some(code), true, || {});
            String::new()
        }
        Some(code) => code,
        None if module => String::new(),
        None => Handle::current()
            .block_on(net.script(url.clone(), &url))
            .map_err(|error| error.to_string())?,
    };
    let parts = Parts::new(
        Arc::clone(net),
        Some(url.clone()),
        Some(mailbox.postman.clone()),
    );
    let config = DocumentConfig {
        base_url: Some(url.to_string()),
        net_provider: Some(Arc::new(parts)),
        font_ctx: Some(fonts),
        // A worker shows nothing, so it doesn't need the browser's own style sheet.
        ua_stylesheets: Vec::new(),
        ..Default::default()
    };
    let scripts = Scripts {
        net: Arc::clone(net),
        page: url.clone(),
        ready,
        current: RefCell::default(),
        names: HashMap::new(),
    };
    let mut script = ScriptDocument::from_markup("", config).with_fetcher(scripts);
    let deliver_token = new_deliver_token();
    prepare_worker(
        &mut script,
        &json!({ "saved": {}, "web": true, "site": site, "worker": { "name": name, "module": module }, "deliverToken": &deliver_token }),
        MOST_LOOPS,
    );
    let complain = |script: &mut ScriptDocument| {
        for error in script.take_js_errors() {
            page.say(json!({ "id": id, "error": plain(&error) }));
        }
    };
    if module {
        let address = json_for_js(&json!(url.as_str()));
        let tok_js = json_for_js(&json!(&deliver_token));
        script.eval(&format!(
            "import({address}).then(() => __crust_deliver({tok_js},{{ id: 0, ready: true }}),\
             (error) => setTimeout(() => {{ throw error }}))"
        ));
    } else {
        script.eval(&code);
    }

    let waker = Waker::from(Arc::new(Wakes(thread::current())));
    mailbox.wake_with(&waker);
    loop {
        for message in script.take_messages() {
            let Ok(wish) = serde_json::from_str(&message) else {
                continue;
            };
            match mailbox.handle(net, &url, wish) {
                Some(Wish::Post { data, .. }) => page.say(json!({ "id": id, "post": data })),
                Some(Wish::Failed { message }) => page.say(json!({ "id": id, "error": message })),
                Some(Wish::End { .. }) => return Ok(()),
                // The rest is for pages only.
                _ => {}
            }
        }
        complain(&mut script);
        if ended.load(Ordering::Relaxed) {
            return Ok(());
        }
        let ran = deliver(&mut mailbox, &mut script, &deliver_token, None)
            | script.poll(Some(Context::from_waker(&waker)));
        if !ran {
            // Without this, what the last piece of work left behind stays until the next piece
            // of work allocates enough, which may never come.
            boa_engine::script::forget_compiled();
            boa_gc::collect_when_idle(IDLE_GARBAGE);
            thread::park();
        } else {
            crate::page::retire_old_scripts();
        }
    }
}

/// What went wrong, without where the engine noticed it.
fn plain(error: &str) -> String {
    let error = error.split_once("JS error in ").map_or(error, |(_, rest)| {
        rest.split_once(": ").map_or(rest, |(_, error)| error)
    });
    let error = error.split(" (unknown at").next().unwrap_or_default();
    let error = error.lines().next().unwrap_or_default().trim();
    format!("Uncaught {error}")
}
