//! How Crust starts, opens windows and filters requests, as CEF callbacks.

use crate::filter::{self, SHIELDS};
use crate::{defaults, pages, renderer, ui};
use cef::*;
use crust_blocker::shields::CookieBlockLevel;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use url::Url;

const NEW_TAB: &str = "chrome://newtab/";
/// Chromium's number for its "New tab" command.
const NEW_TAB_COMMAND: i32 = 34014;

/// Open tabs across all windows. Crust exits with the last one.
static OPEN_TABS: AtomicUsize = AtomicUsize::new(0);

/// Addresses from the command line that still need a tab.
static WAITING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Tabs Crust knows about, by browser identifier, with the address of their main page.
static TABS: LazyLock<Mutex<HashMap<i32, String>>> = LazyLock::new(Mutex::default);

/// HTTP addresses whose HTTPS upgrade failed, so the fallback load isn't upgraded again.
static NO_UPGRADE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// HTTPS addresses Crust upgraded to, with the HTTP address to fall back to.
static UPGRADED: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// Hosts whose JavaScript Crust turned off for "Block scripts".
static SCRIPTS_BLOCKED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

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

/// The address of the main page open in a tab.
pub fn tab_url(browser: &Browser) -> String {
    let id = browser.identifier();
    if let Some(url) = lock(&TABS).get(&id)
        && !url.is_empty()
    {
        return url.clone();
    }
    browser
        .main_frame()
        .map(|frame| CefString::from(&frame.url()).to_string())
        .unwrap_or_default()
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

wrap_app! {
    pub struct CrustApp;

    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(CrustProcess::new())
        }

        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(renderer::CrustRenderer::new())
        }

        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            if let Some(registrar) = registrar {
                let options = SchemeOptions::STANDARD.get_raw()
                    | SchemeOptions::SECURE.get_raw()
                    | SchemeOptions::CORS_ENABLED.get_raw()
                    | SchemeOptions::FETCH_ENABLED.get_raw();
                registrar.add_custom_scheme(Some(&CefString::from("crust")), options);
            }
        }
    }
}

wrap_browser_process_handler! {
    struct CrustProcess;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            filter::prepare();
            let profile = request_context_cef_create_context_shared(
                request_context_get_global_context().as_mut(),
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

            let mut pages: VecDeque<_> = std::env::args()
                .skip(1)
                .filter(|arg| !arg.starts_with('-'))
                .collect();
            let first = pages.pop_front().unwrap_or_else(|| NEW_TAB.to_owned());
            *lock(&WAITING) = pages;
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

/// Applies "Block scripts" as Chromium's per-site JavaScript content setting,
/// which also stops inline scripts. Sites no longer blocked go back to the default.
pub fn apply_script_settings() {
    let Some(profile) = profile() else { return };
    let settings = SHIELDS.settings();
    let mut hosts: Vec<String> = settings.site_overrides.keys().cloned().collect();
    for (_, url) in tabs() {
        if let Some(host) = Url::parse(&url)
            .ok()
            .and_then(|url| crust_blocker::shields::host_key(&url))
        {
            hosts.push(host);
        }
    }
    let previously = lock(&SCRIPTS_BLOCKED).clone();
    hosts.extend(previously.iter().cloned());
    hosts.sort();
    hosts.dedup();
    let mut now = HashSet::new();
    for host in &hosts {
        let block = settings.effective_for(host).should_block_scripts();
        if block {
            now.insert(host.clone());
        }
        if block || previously.contains(host) {
            let value = if block {
                ContentSettingValues::BLOCK
            } else {
                ContentSettingValues::DEFAULT
            };
            for scheme in ["https", "http"] {
                let url = CefString::from(format!("{scheme}://{host}/").as_str());
                profile.set_content_setting(
                    Some(&url),
                    Some(&url),
                    ContentSettingTypes::JAVASCRIPT,
                    value,
                );
            }
        }
    }
    *lock(&SCRIPTS_BLOCKED) = now;
}

/// Tells every tab's renderer about changed Shields settings, and refreshes
/// the hiding rules and the toolbar button.
pub fn shields_changed() {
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
        // The window isn't ready for commands until this callback has returned.
        post_task(ThreadId::UI, Some(&mut OpenTab::new(browser.clone())));
    }
}

wrap_task! {
    struct OpenTab {
        browser: Browser,
    }

    impl Task {
        fn execute(&self) {
            if let Some(host) = self.browser.host() {
                host.execute_chrome_command(NEW_TAB_COMMAND, WindowOpenDisposition::CURRENT_TAB);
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
                ui::refresh();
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
                SHIELDS.begin_tab_page(browser.identifier());
                renderer::send_settings(frame);
                ui::refresh();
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
                // The upgrade worked, so its HTTP address may be upgraded again later.
                if let Some(http) = lock(&UPGRADED).remove(&page) {
                    lock(&NO_UPGRADE).remove(&http);
                }
                if let Some(script) = filter::hiding_script(&page) {
                    frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
                }
                ui::refresh();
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
            let fallback = lock(&UPGRADED).remove(&failed);
            if let Some(http) = fallback {
                lock(&NO_UPGRADE).insert(http.clone());
                frame.load_url(Some(&CefString::from(http.as_str())));
            }
        }
    }
}

wrap_request_handler! {
    struct CrustRequests;

    impl RequestHandler {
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
    if !filter::is_web(&url) {
        return None;
    }
    let kind = request.resource_type();
    let main =
        kind == ResourceType::MAIN_FRAME || kind == ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME;
    let site = site_of(request, initiator, main);
    let site_url = Url::parse(&site).ok()?;
    let policy = SHIELDS.effective_for_url(&site_url);
    let tab = browser.as_deref().map(Browser::identifier).unwrap_or(-1);

    let mut block = None;
    // Pages the user opens are never blocked, only what those pages load.
    if !main && let Ok(target) = Url::parse(&url) {
        let same = filter::is_same_site(&url, &site);
        block = SHIELDS.check_request(&target, &site_url, filter::name(kind), same, tab);
    }

    let upgrade = if block.is_none() && url.starts_with("http://") {
        let skip = main && lock(&NO_UPGRADE).contains(&url);
        if skip {
            None
        } else {
            filter::upgrade_target(&url, &site)
        }
    } else {
        None
    };
    if let (Some(https), true) = (&upgrade, main) {
        lock(&UPGRADED).insert(https.clone(), url.clone());
    }

    let cookies = if policy.enabled {
        policy.cookie_block
    } else {
        CookieBlockLevel::AllowAll
    };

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

pub fn profile_ref(f: impl FnOnce(&mut Option<RequestContext>)) {
    PROFILE.with_borrow_mut(|profile| f(profile));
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
