//! How Crust starts, opens windows and filters requests, as CEF callbacks.

use crate::{cdm, defaults, filter, urls};
use cef::*;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

const NEW_TAB: &str = "chrome://newtab/";
/// Chromium's number for its "New tab" command (`IDC_NEW_TAB`).
const NEW_TAB_COMMAND: i32 = 34014;
/// Chromium's number for its "New split view with current tab" command (`IDC_NEW_SPLIT_TAB`).
const NEW_SPLIT_TAB_COMMAND: i32 = 34057;

/// Open tabs across all windows. Crust exits with the last one.
static OPEN_TABS: AtomicUsize = AtomicUsize::new(0);

/// When `--split` is passed with two URLs, open the second tab in Split View.
static OPEN_NEXT_SPLIT: AtomicBool = AtomicBool::new(false);

/// Addresses from the command line that still need a tab.
static WAITING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

thread_local! {
    /// The profile, with Crust's request filter attached. UI thread only.
    static PROFILE: RefCell<Option<RequestContext>> = const { RefCell::new(None) };
}

/// Lets go of everything CEF owns. Call before shutting it down.
pub fn release() {
    PROFILE.take();
}

/// Chromium switches that keep it from contacting Google or other services in
/// the background. Each is one Chromium already knows. See `defaults.rs` for
/// the matching settings.
const PRIVATE_SWITCHES: &[&str] = &[
    // Scheduled work that isn't needed to show a page: periodic component polls,
    // Safe Browsing list updates, variations and other background requests.
    // (`--disable-component-update` is intentionally omitted so on-demand
    // Widevine CDM installation in `cdm.rs` still works on fresh profiles.)
    "disable-background-networking",
    // Reports about failed requests to the sites that asked for them.
    "disable-domain-reliability",
    // Crash dumps.
    "disable-breakpad",
    // Usage statistics are still counted, but never uploaded.
    "metrics-recording-only",
    // The extra requests that `<a ping>` links send when clicked.
    "no-pings",
    // Signing in to Chrome and syncing with Google.
    "disable-sync",
    // Sample extensions that Chrome installs on its own the first time.
    "disable-default-apps",
];

/// Chromium features turned off with `--disable-features`.
const PRIVATE_FEATURES: &[&str] = &[
    // Downloads of hints from Google's optimization guide.
    "OptimizationHints",
    // Queries to Google's autofill server. Autofill from saved data still works.
    "AutofillServerCommunication",
    // Cast: looks for Chromecast devices on the local network.
    "MediaRouter",
    // Queries to Google's time server.
    "NetworkTimeServiceQuerying",
];

/// Adds Crust's privacy switches to `command_line`. Features that the user or
/// a test already turned off with `--disable-features` stay off.
fn add_private_switches(command_line: &CommandLine) {
    for name in PRIVATE_SWITCHES {
        command_line.append_switch(Some(&CefString::from(*name)));
    }
    let name = CefString::from("disable-features");
    let given = CefString::from(&command_line.switch_value(Some(&name))).to_string();
    let mut features: Vec<&str> = given.split(',').filter(|f| !f.is_empty()).collect();
    for feature in PRIVATE_FEATURES {
        if !features.contains(feature) {
            features.push(feature);
        }
    }
    let value = CefString::from(features.join(",").as_str());
    command_line.append_switch_with_value(Some(&name), Some(&value));
}

wrap_app! {
    pub struct CrustApp;

    impl App {
        // Runs in the browser process and in every child process, before
        // Chromium reads the command line.
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            if let Some(command_line) = command_line {
                add_private_switches(command_line);
            }
        }

        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            if let Some(registrar) = registrar {
                urls::register_scheme(registrar);
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(CrustProcess::new())
        }
    }
}

wrap_browser_process_handler! {
    struct CrustProcess;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            filter::prepare();
            cdm::ensure_widevine();
            let profile = request_context_cef_create_context_shared(
                request_context_get_global_context().as_mut(),
                Some(&mut CrustContext::new()),
            );
            PROFILE.set(profile);

            let split_mode = std::env::args().skip(1).any(|arg| arg == "--split");
            let mut pages: VecDeque<_> = std::env::args()
                .skip(1)
                .filter(|arg| !arg.starts_with('-'))
                .map(|url| urls::resolve(&url).unwrap_or(url))
                .collect();
            let first = pages.pop_front().unwrap_or_else(|| NEW_TAB.to_owned());
            OPEN_NEXT_SPLIT.store(split_mode && !pages.is_empty(), Ordering::Relaxed);
            *WAITING.lock().unwrap_or_else(PoisonError::into_inner) = pages;
            open_window(&first);
        }

        // Windows and tabs that Chromium opens itself also get Crust's handlers.
        fn default_client(&self) -> Option<Client> {
            Some(CrustClient::new())
        }

        fn default_request_context_handler(&self) -> Option<RequestContextHandler> {
            Some(CrustContext::new())
        }
    }
}

fn open_window(url: &str) {
    let window = WindowInfo {
        runtime_style: RuntimeStyle::CHROME,
        ..Default::default()
    }
    .set_as_popup(Default::default(), "Crust");
    PROFILE.with_borrow_mut(|profile| {
        browser_host_create_browser(
            Some(&window),
            Some(&mut CrustClient::new()),
            Some(&CefString::from(url)),
            Some(&BrowserSettings::default()),
            None,
            profile.as_mut(),
        );
    });
}

wrap_client! {
    struct CrustClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(CrustLifeSpan::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(CrustLoad::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(CrustRequests::new())
        }
    }
}

wrap_life_span_handler! {
    struct CrustLifeSpan;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let first = OPEN_TABS.fetch_add(1, Ordering::Relaxed) == 0;
            if let Some(browser) = browser {
                open_waiting(browser, first);
            }
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            if OPEN_TABS.fetch_sub(1, Ordering::Relaxed) == 1 {
                quit_message_loop();
            }
        }
    }
}

/// Gives a new tab the next waiting address, then asks for a tab for the one after.
fn open_waiting(browser: &Browser, first: bool) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    if !first && let (Some(url), Some(frame)) = (waiting.pop_front(), browser.main_frame()) {
        frame.load_url(Some(&CefString::from(url.as_str())));
    }
    if !waiting.is_empty() {
        let command = if OPEN_NEXT_SPLIT.swap(false, Ordering::Relaxed) {
            NEW_SPLIT_TAB_COMMAND
        } else {
            NEW_TAB_COMMAND
        };
        // The window isn't ready for commands until this callback has returned.
        post_task(
            ThreadId::UI,
            Some(&mut OpenTab::new(browser.clone(), command)),
        );
    }
}

wrap_task! {
    struct OpenTab {
        browser: Browser,
        command: i32,
    }

    impl Task {
        fn execute(&self) {
            if let Some(host) = self.browser.host() {
                host.execute_chrome_command(self.command, WindowOpenDisposition::CURRENT_TAB);
            }
        }
    }
}

wrap_load_handler! {
    struct CrustLoad;

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition: TransitionType,
        ) {
            let Some(frame) = frame else { return };
            let page = CefString::from(&frame.url()).to_string();
            if let Some(script) = filter::hiding_script(&page) {
                frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
            }
        }
    }
}

wrap_request_handler! {
    struct CrustRequests;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            if let (Some(frame), Some(request)) = (frame, request) {
                let url = CefString::from(&request.url()).to_string();
                if let Some(target) = urls::resolve(&url) {
                    frame.load_url(Some(&CefString::from(target.as_str())));
                    return 1;
                }
            }
            0
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            initiator: Option<&CefString>,
            _disable_default: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            stop_if_blocked(request, initiator)
        }
    }
}

wrap_request_context_handler! {
    struct CrustContext;

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, profile: Option<&mut RequestContext>) {
            if let Some(profile) = profile {
                defaults::apply(profile);
            }
        }

        // Covers requests with no tab of their own, such as those from service workers.
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            initiator: Option<&CefString>,
            _disable_default: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            stop_if_blocked(request, initiator)
        }
    }
}

/// Returns a handler that cancels the request if a filter matches. Everything
/// else takes Chromium's normal path untouched.
fn stop_if_blocked(
    request: Option<&mut Request>,
    initiator: Option<&CefString>,
) -> Option<ResourceRequestHandler> {
    let (request, page) = (request?, initiator?.to_string());
    let kind = request.resource_type();
    // Pages the user opens are never blocked, only what those pages load.
    if kind == ResourceType::MAIN_FRAME || kind == ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME {
        return None;
    }
    let url = CefString::from(&request.url()).to_string();
    filter::blocks(&url, &page, kind).then(StopRequest::new)
}

wrap_resource_request_handler! {
    struct StopRequest;

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            ReturnValue::CANCEL
        }
    }
}
