//! How Crust starts, opens windows and filters requests, as CEF callbacks.

use crate::filter::{self, SHIELDS};
use crate::{cdm, defaults, pages, renderer, ui, urls};
use cef::*;
use crust_blocker::shields::CookieBlockLevel;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use url::Url;

const NEW_TAB: &str = "chrome://newtab/";
/// Chromium's number for its "New tab" command.
const NEW_TAB_COMMAND: i32 = 34014;
/// Chromium's number for its "New split view with current tab" command (`IDC_NEW_SPLIT_TAB`).
const NEW_SPLIT_TAB_COMMAND: i32 = 34057;

/// Open tabs across all windows. Crust exits with the last one.
static OPEN_TABS: AtomicUsize = AtomicUsize::new(0);

/// When `--split` is passed with two URLs, open the second tab in Split View.
static OPEN_NEXT_SPLIT: AtomicBool = AtomicBool::new(false);

/// Addresses from the command line that still need a tab.
static WAITING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Tabs Crust knows about, by browser identifier, with the address of their main page.
static TABS: LazyLock<Mutex<HashMap<i32, String>>> = LazyLock::new(Mutex::default);

/// Hosts (`host` or `host:port`) whose HTTPS upgrade failed, so neither the
/// fallback page nor its same-host subresources are upgraded again.
static NO_UPGRADE_HOSTS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// HTTPS addresses Crust upgraded to, with the HTTP address to fall back to.
static UPGRADED: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

fn upgrade_host_key_url(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

fn upgrade_host_key(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    upgrade_host_key_url(&url)
}

/// Hosts whose JavaScript Crust turned off for "Block scripts".
static SCRIPTS_BLOCKED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Hosts whose cookies Crust turned off completely for "Block all cookies".
static COOKIES_BLOCKED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

thread_local! {
    /// The profile, with Crust's request filter attached. UI thread only.
    static PROFILE: RefCell<Option<RequestContext>> = const { RefCell::new(None) };
    /// Open tabs, by browser identifier. UI thread only.
    static BROWSERS: RefCell<HashMap<i32, Browser>> = RefCell::new(HashMap::new());
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets go of everything CEF owns. Call before shutting it down.
pub fn release() {
    ui::close_all();
    BROWSERS.with_borrow_mut(|all| all.clear());
    PROFILE.take();
}

fn set_tab_url(browser: &Browser, url: &str) {
    lock(&TABS).insert(browser.identifier(), url.to_owned());
}

/// Every open tab and its address.
pub fn tabs() -> Vec<(i32, String)> {
    lock(&TABS)
        .iter()
        .map(|(id, url)| (*id, url.clone()))
        .collect()
}

pub fn browser_by_id(id: i32) -> Option<Browser> {
    BROWSERS.with_borrow(|all| all.get(&id).cloned())
}

pub fn profile() -> Option<RequestContext> {
    PROFILE.with_borrow(|profile| profile.clone())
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

/// Loads Crust's built-in pinned Shields toolbar extension alongside any
/// user-specified `--load-extension` paths (unless `--disable-extensions-except`
/// explicitly isolates extensions, as in extension harness tests).
fn add_shields_extension(command_line: &CommandLine) {
    if command_line.has_switch(Some(&CefString::from("disable-extensions-except"))) != 0 {
        return;
    }
    let Some(ext_dir) = crate::shields_ext::prepared_dir() else {
        return;
    };
    let ext_path = ext_dir.to_string_lossy();
    let switch = CefString::from("load-extension");
    let existing = CefString::from(&command_line.switch_value(Some(&switch))).to_string();
    let combined = if existing.is_empty() {
        ext_path.into_owned()
    } else if existing
        .split(',')
        .any(|p| p.eq_ignore_ascii_case(&ext_path))
    {
        existing
    } else {
        format!("{existing},{ext_path}")
    };
    command_line.append_switch_with_value(Some(&switch), Some(&CefString::from(combined.as_str())));
}

wrap_app! {
    pub struct CrustApp;

    impl App {
        // Runs in the browser process and in every child process, before
        // Chromium reads the command line.
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            if let Some(command_line) = command_line {
                add_private_switches(command_line);
                let is_browser_process = process_type
                    .map(CefString::to_string)
                    .is_none_or(|t| t.is_empty());
                if is_browser_process {
                    add_shields_extension(command_line);
                }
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

        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(renderer::CrustRenderer::new())
        }
    }
}

wrap_browser_process_handler! {
    struct CrustProcess;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            filter::prepare();
            let mut global = request_context_get_global_context();
            if let Some(global_ctx) = global.as_ref() {
                global_ctx.register_scheme_handler_factory(
                    Some(&CefString::from("crust")),
                    None,
                    Some(&mut pages::CrustScheme::new()),
                );
            }
            let profile = request_context_cef_create_context_shared(
                global.as_mut(),
                Some(&mut CrustContext::new()),
            );
            if let Some(profile) = profile.as_ref() {
                profile.register_scheme_handler_factory(
                    Some(&CefString::from("crust")),
                    None,
                    Some(&mut pages::CrustScheme::new()),
                );
            }
            PROFILE.set(profile);
            apply_script_settings();
            ui::start();

            let split_mode = std::env::args().skip(1).any(|arg| arg == "--split");
            let mut pages: VecDeque<_> = std::env::args()
                .skip(1)
                .filter(|arg| !arg.starts_with('-'))
                .map(|url| urls::resolve(&url).unwrap_or(url))
                .collect();
            let first = pages.pop_front().unwrap_or_else(|| NEW_TAB.to_owned());
            OPEN_NEXT_SPLIT.store(split_mode && !pages.is_empty(), Ordering::Relaxed);
            *lock(&WAITING) = pages;
            open_window(&first);
            cdm::ensure_widevine();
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

/// Extra information handed to the renderer with each new tab: the Shields settings.
pub fn extra_info() -> Option<DictionaryValue> {
    let info = dictionary_value_create()?;
    let json = renderer::settings_json();
    info.set_string(
        Some(&CefString::from("crust_shields")),
        Some(&CefString::from(json.as_str())),
    );
    Some(info)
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
            extra_info().as_mut(),
            profile.as_mut(),
        );
    });
}

/// Opens an address in a new tab of the window that this tab belongs to.
#[allow(dead_code)]
pub fn open_tab(browser: &Browser, url: &str) {
    lock(&WAITING).push_back(url.to_owned());
    if let Some(host) = browser.host() {
        host.execute_chrome_command(NEW_TAB_COMMAND, WindowOpenDisposition::CURRENT_TAB);
    }
}

/// Reloads a tab.
#[allow(dead_code)]
pub fn reload(browser: &Browser) {
    browser.reload();
}

/// Applies per-site Chromium content settings for Shields:
/// - "Block scripts" -> `JAVASCRIPT = BLOCK` (also stops inline scripts)
/// - "Block all cookies" -> `COOKIES = BLOCK` (also enforces `document.cookie` / `cookieEnabled`)
pub fn apply_script_settings() {
    let Some(profile) = profile() else { return };
    let settings = SHIELDS.settings();
    let mut hosts: Vec<String> = settings.site_overrides.keys().cloned().collect();
    let mut tab_origins: HashMap<String, Vec<String>> = HashMap::new();
    for (_, url) in tabs() {
        if let Ok(parsed) = Url::parse(&url)
            && let Some(host) = crust_blocker::shields::host_key(&parsed)
        {
            hosts.push(host.clone());
            if let Some(port) = parsed.port() {
                tab_origins.entry(host).or_default().push(format!(
                    "{}://{}:{}/",
                    parsed.scheme(),
                    parsed.host_str().unwrap_or_default(),
                    port
                ));
            }
        }
    }
    let prev_scripts = lock(&SCRIPTS_BLOCKED).clone();
    let prev_cookies = lock(&COOKIES_BLOCKED).clone();
    hosts.extend(prev_scripts.iter().cloned());
    hosts.extend(prev_cookies.iter().cloned());
    hosts.sort();
    hosts.dedup();
    let mut now_scripts = HashSet::new();
    let mut now_cookies = HashSet::new();
    for host in &hosts {
        let policy = settings.effective_for(host);
        let block_js = policy.should_block_scripts();
        let block_all_cookies = !policy.should_allow_script_cookies();
        if block_js {
            now_scripts.insert(host.clone());
        }
        if block_all_cookies {
            now_cookies.insert(host.clone());
        }
        let apply = |kind: ContentSettingTypes, block: bool| {
            let value = if block {
                ContentSettingValues::BLOCK
            } else {
                ContentSettingValues::DEFAULT
            };
            for scheme in ["https", "http"] {
                let url = CefString::from(format!("{scheme}://{host}/").as_str());
                profile.set_content_setting(Some(&url), Some(&url), kind, value);
            }
            if let Some(origins) = tab_origins.get(host) {
                for origin in origins {
                    let url = CefString::from(origin.as_str());
                    profile.set_content_setting(Some(&url), Some(&url), kind, value);
                }
            }
        };
        if block_js || prev_scripts.contains(host) {
            apply(ContentSettingTypes::JAVASCRIPT, block_js);
        }
        if block_all_cookies || prev_cookies.contains(host) {
            apply(ContentSettingTypes::COOKIES, block_all_cookies);
        }
    }
    *lock(&SCRIPTS_BLOCKED) = now_scripts;
    *lock(&COOKIES_BLOCKED) = now_cookies;
}

/// Ensures Chromium's JavaScript and Cookie content settings match Shields before
/// a navigation commits, including non-default ports.
fn apply_script_setting_for_url(raw_url: &str) {
    let Some(profile) = profile() else { return };
    let Ok(parsed) = Url::parse(raw_url) else {
        return;
    };
    let Some(host) = crust_blocker::shields::host_key(&parsed) else {
        return;
    };
    let policy = SHIELDS.effective_for_url(&parsed);
    let origin = match parsed.port() {
        Some(port) => format!(
            "{}://{}:{}/",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default(),
            port
        ),
        None => format!("{}://{}/", parsed.scheme(), host),
    };
    let url = CefString::from(origin.as_str());

    let block_js = policy.should_block_scripts();
    if block_js || lock(&SCRIPTS_BLOCKED).contains(&host) {
        let value = if block_js {
            lock(&SCRIPTS_BLOCKED).insert(host.clone());
            ContentSettingValues::BLOCK
        } else {
            lock(&SCRIPTS_BLOCKED).remove(&host);
            ContentSettingValues::DEFAULT
        };
        profile.set_content_setting(
            Some(&url),
            Some(&url),
            ContentSettingTypes::JAVASCRIPT,
            value,
        );
    }

    let block_all_cookies = !policy.should_allow_script_cookies();
    if block_all_cookies || lock(&COOKIES_BLOCKED).contains(&host) {
        let value = if block_all_cookies {
            lock(&COOKIES_BLOCKED).insert(host.clone());
            ContentSettingValues::BLOCK
        } else {
            lock(&COOKIES_BLOCKED).remove(&host);
            ContentSettingValues::DEFAULT
        };
        profile.set_content_setting(Some(&url), Some(&url), ContentSettingTypes::COOKIES, value);
    }
}

fn shields_changed_on_ui() {
    apply_script_settings();
    let ids: Vec<i32> = BROWSERS.with_borrow(|all| all.keys().copied().collect());
    for id in ids {
        if let Some(browser) = browser_by_id(id)
            && let Some(frame) = browser.main_frame()
        {
            renderer::send_settings(&frame);
            let page = CefString::from(&frame.url()).to_string();
            if let Some(script) = filter::hiding_script(&page) {
                frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
            }
        }
    }
    ui::refresh();
}

/// Tells every tab's renderer about changed Shields settings, and refreshes
/// the hiding rules and the toolbar button. Safe to call from any CEF thread.
pub fn shields_changed() {
    on_ui(shields_changed_on_ui);
}

/// Applies changed Shields settings on the UI thread before reloading `tab`.
pub fn shields_changed_and_reload(tab: i32) {
    on_ui(move || {
        shields_changed_on_ui();
        // `RequestContext::set_content_setting` posts its HostContentSettingsMap
        // update asynchronously on the UI thread; delay the reload slightly so
        // updated JavaScript content settings reach the renderer before reload.
        post_delayed_task(ThreadId::UI, Some(&mut ReloadTab::new(tab)), 50);
    });
}

wrap_task! {
    struct ReloadTab {
        tab: i32,
    }

    impl Task {
        fn execute(&self) {
            if let Some(browser) = browser_by_id(self.tab) {
                browser.reload_ignore_cache();
            }
        }
    }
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

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(CrustDisplay::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(CrustKeyboard::new())
        }
    }
}

wrap_life_span_handler! {
    struct CrustLifeSpan;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let first = OPEN_TABS.fetch_add(1, Ordering::Relaxed) == 0;
            if let Some(browser) = browser {
                if pages::is_panel(browser) {
                    pages::panel_created(browser);
                } else {
                    BROWSERS.with_borrow_mut(|all| {
                        all.insert(browser.identifier(), browser.clone());
                    });
                    set_tab_url(browser, "");
                    ui::tab_created(browser);
                }
                open_waiting(browser, first);
            }
        }

        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            if let Some(slot) = extra_info
                && slot.is_none()
            {
                *slot = extra_info_value();
            }
            0
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                let id = browser.identifier();
                lock(&TABS).remove(&id);
                BROWSERS.with_borrow_mut(|all| {
                    all.remove(&id);
                });
                SHIELDS.forget_tab(id);
                ui::tab_closed(browser);
                pages::closed(browser);
            }
            if OPEN_TABS.fetch_sub(1, Ordering::Relaxed) == 1 {
                quit_message_loop();
            }
        }
    }
}

fn extra_info_value() -> Option<DictionaryValue> {
    extra_info()
}

/// Gives a new tab the next waiting address, then asks for a tab for the one after.
fn open_waiting(browser: &Browser, first: bool) {
    let mut waiting = lock(&WAITING);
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

wrap_display_handler! {
    struct CrustDisplay;

    impl DisplayHandler {
        fn on_console_message(
            &self,
            browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: i32,
        ) -> i32 {
            let (Some(browser), Some(message)) = (browser, message) else {
                return 0;
            };
            pages::picked(browser, &message.to_string()).into()
        }

        fn on_address_change(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            let (Some(browser), Some(frame)) = (browser, frame) else {
                return;
            };
            if frame.is_main() != 0 && !pages::is_panel(browser) {
                let url = url.map(CefString::to_string).unwrap_or_default();
                set_tab_url(browser, &url);
                ui::mark_active(browser);
                ui::refresh_buttons();
            }
        }
    }
}

wrap_keyboard_handler! {
    struct CrustKeyboard;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut sys::MSG>,
            _is_keyboard_shortcut: Option<&mut i32>,
        ) -> i32 {
            let (Some(browser), Some(event)) = (browser, event) else {
                return 0;
            };
            if ui::is_shields_shortcut(event) {
                ui::toggle_panel(browser);
                return 1;
            }
            0
        }
    }
}

wrap_load_handler! {
    struct CrustLoad;

    impl LoadHandler {
        fn on_load_start(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition: TransitionType,
        ) {
            let Some(frame) = frame else { return };
            let page = CefString::from(&frame.url()).to_string();
            if frame.is_main() != 0
                && let Some(browser) = browser.as_deref()
                && !pages::is_panel(browser)
            {
                set_tab_url(browser, &page);
                renderer::send_settings(frame);
                ui::mark_active(browser);
                ui::refresh_buttons();
            }
            if let Some(script) = filter::hiding_script(&page) {
                frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
            }
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            let Some(frame) = frame else {
                return;
            };
            if frame.is_main() != 0 {
                let page = CefString::from(&frame.url()).to_string();
                // The upgrade worked, so this host may be upgraded again later.
                if let Some(http) = lock(&UPGRADED).remove(&page)
                    && let Some(key) = upgrade_host_key(&http)
                {
                    lock(&NO_UPGRADE_HOSTS).remove(&key);
                }
                if let Some(script) = filter::hiding_script(&page) {
                    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
                }
                ui::refresh_buttons();
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            _error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let (Some(frame), Some(failed)) = (frame, failed_url) else {
                return;
            };
            if error_code == Errorcode::ABORTED || frame.is_main() == 0 {
                return;
            }
            let failed = failed.to_string();
            if let Some(target) = urls::resolve(&failed)
                && target != failed
            {
                frame.load_url(Some(&CefString::from(target.as_str())));
                return;
            }
            let fallback = lock(&UPGRADED).remove(&failed);
            if let Some(http) = fallback {
                if let Some(key) = upgrade_host_key(&http) {
                    lock(&NO_UPGRADE_HOSTS).insert(key);
                }
                frame.load_url(Some(&CefString::from(http.as_str())));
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
                if url.len() >= 8
                    && url[..8].eq_ignore_ascii_case("crust://")
                    && !pages::is_trusted_crust_navigation(request)
                {
                    return 1;
                }
                if let Some(target) = urls::resolve(&url) {
                    frame.load_url(Some(&CefString::from(target.as_str())));
                    return 1;
                }
                if frame.is_main() != 0 {
                    apply_script_setting_for_url(&url);
                }
            }
            0
        }

        fn resource_request_handler(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            initiator: Option<&CefString>,
            _disable_default: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            shield_request(browser, request, initiator)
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
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _is_navigation: i32,
            _is_download: i32,
            initiator: Option<&CefString>,
            _disable_default: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            shield_request(browser, request, initiator)
        }
    }
}

/// Works out which site a request belongs to: the page that started it, or the
/// request itself for pages the user opens.
fn site_of(request: &Request, initiator: Option<&CefString>, main: bool) -> String {
    let initiator = initiator.map(CefString::to_string).unwrap_or_default();
    if !main && filter::is_web(&initiator) {
        return initiator;
    }
    let first_party = CefString::from(&request.first_party_for_cookies()).to_string();
    if filter::is_web(&first_party) {
        return first_party;
    }
    if filter::is_web(&initiator) {
        return initiator;
    }
    CefString::from(&request.url()).to_string()
}

/// Returns a handler that applies this site's Shields to the request: blocking
/// ads, trackers and scripts, upgrading HTTP to HTTPS, and filtering cookies.
fn shield_request(
    browser: Option<&mut Browser>,
    request: Option<&mut Request>,
    initiator: Option<&CefString>,
) -> Option<ResourceRequestHandler> {
    let request = request?;
    let url = CefString::from(&request.url()).to_string();
    if url.len() >= 8 && url[..8].eq_ignore_ascii_case("crust://") {
        let init = initiator.map(CefString::to_string);
        if !pages::is_trusted_crust_request(init.as_deref(), request) {
            return Some(ShieldRequest::new(
                true,
                None,
                CookieBlockLevel::AllowAll,
                url,
            ));
        }
        return None;
    }
    if !filter::is_web(&url) || crate::shields_ext::is_bridge_url(&url) {
        return None;
    }
    let kind = request.resource_type();
    let main =
        kind == ResourceType::MAIN_FRAME || kind == ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME;
    let target = Url::parse(&url).ok()?;
    let site = site_of(request, initiator, main);
    let site_url = if site == url {
        target.clone()
    } else {
        Url::parse(&site).ok()?
    };
    let policy = SHIELDS.effective_for_url(&site_url);
    let tab = browser.as_deref().map(Browser::identifier).unwrap_or(-1);
    let same = main || filter::is_same_site_urls(&target, &site_url);

    let mut block = None;
    // Pages the user opens are never blocked, only what those pages load.
    if !main {
        block = SHIELDS.check_request_with_policy(
            policy,
            &target,
            &site_url,
            filter::name(kind),
            same,
            tab,
        );
        if block.is_some() {
            on_ui(ui::refresh_buttons);
        }
    }

    let upgrade = if block.is_none() && policy.should_upgrade_https(&target) {
        let skip = upgrade_host_key_url(&target)
            .is_some_and(|key| lock(&NO_UPGRADE_HOSTS).contains(&key));
        if skip {
            None
        } else {
            let mut https = target.clone();
            https.set_scheme("https").ok().map(|()| String::from(https))
        }
    } else {
        None
    };
    if main && tab >= 0 && upgrade.is_none() {
        // Reset per-tab blocked log here on the IO thread before this
        // navigation's subresources start firing (avoids racing with UI on_load_start).
        SHIELDS.begin_tab_page(tab);
    }
    if let (Some(https), true) = (&upgrade, main) {
        lock(&UPGRADED).insert(https.clone(), url.clone());
    }

    let cookies = if policy.enabled {
        policy.cookie_block
    } else {
        CookieBlockLevel::AllowAll
    };

    // Fast path: safe same-site requests that aren't blocked or upgraded don't
    // need a C++ CEF ResourceRequestHandler + CookieAccessFilter wrapper.
    if block.is_none()
        && upgrade.is_none()
        && (cookies == CookieBlockLevel::AllowAll
            || (cookies == CookieBlockLevel::CrossSite && same))
    {
        return None;
    }

    Some(ShieldRequest::new(block.is_some(), upgrade, cookies, site))
}

wrap_resource_request_handler! {
    struct ShieldRequest {
        block: bool,
        upgrade: Option<String>,
        cookies: CookieBlockLevel,
        site: String,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            if self.block {
                return ReturnValue::CANCEL;
            }
            if let (Some(https), Some(request)) = (&self.upgrade, request) {
                request.set_url(Some(&CefString::from(https.as_str())));
            }
            ReturnValue::CONTINUE
        }

        fn cookie_access_filter(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
        ) -> Option<CookieAccessFilter> {
            (self.cookies != CookieBlockLevel::AllowAll)
                .then(|| ShieldCookies::new(self.cookies, self.site.clone()))
        }
    }
}

fn cookie_allowed(level: CookieBlockLevel, site: &str, request: Option<&mut Request>) -> bool {
    match level {
        CookieBlockLevel::AllowAll => true,
        CookieBlockLevel::All => false,
        CookieBlockLevel::CrossSite => {
            let Some(request) = request else { return true };
            let url = CefString::from(&request.url()).to_string();
            let first_party = CefString::from(&request.first_party_for_cookies()).to_string();
            let top = if filter::is_web(&first_party) {
                first_party
            } else {
                site.to_owned()
            };
            filter::is_same_site(&url, &top)
        }
    }
}

wrap_cookie_access_filter! {
    struct ShieldCookies {
        level: CookieBlockLevel,
        site: String,
    }

    impl CookieAccessFilter {
        fn can_send_cookie(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _cookie: Option<&Cookie>,
        ) -> i32 {
            cookie_allowed(self.level, &self.site, request).into()
        }

        fn can_save_cookie(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _response: Option<&mut Response>,
            _cookie: Option<&Cookie>,
        ) -> i32 {
            cookie_allowed(self.level, &self.site, request).into()
        }
    }
}

/// The main page address of the tab with this browser identifier, from any thread.
pub fn tab_url_by_id(id: i32) -> Option<String> {
    lock(&TABS).get(&id).cloned()
}

/// Runs something on the UI thread, where browser objects are kept.
pub fn on_ui(f: impl FnOnce() + Send + 'static) {
    if currently_on(ThreadId::UI) != 0 {
        f();
    } else {
        post_task(
            ThreadId::UI,
            Some(&mut UiTask::new(std::sync::Arc::new(Mutex::new(Some(
                Box::new(f),
            ))))),
        );
    }
}

type Job = Box<dyn FnOnce() + Send>;

wrap_task! {
    struct UiTask {
        job: std::sync::Arc<Mutex<Option<Job>>>,
    }

    impl Task {
        fn execute(&self) {
            let job = self.job.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(job) = job {
                job();
            }
        }
    }
}
