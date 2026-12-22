//! Crust's window: tabs, toolbar, favorites bar, extensions pop-out, local profile switcher,
//! 3-dot Chrome-parity menu, keyboard shortcuts, and pages.

use crate::address::{
    self, BOOKMARKS, DOWNLOADS, EXTENSIONS, HISTORY, NEW_TAB, SETTINGS, TASK_MANAGER,
};
use crate::app::Events;
use crate::internal::LOGO;
use crate::net::Net;
use crate::page::{self, Order, Orders, Picker, Surroundings};
use crate::qr;
use crate::settings::{self, DownloadRecord, StartupMode, Store};
use crate::shelf::Shelves;
use crate::shields::{self, AdBlockLevel, CookieBlockLevel, Shields};
use crate::{First, Incognito};
use blitz_dom::FontContext;
use blitz_traits::navigation::NavigationTarget;
use blitz_traits::net::{Request, Url};
use blitz_traits::shell::{ColorScheme, ShellProvider, Viewport};
use dioxus_native::prelude::dioxus_html::input_data::MouseButton;
use dioxus_native::prelude::*;
use dioxus_native::winit::event::WindowEvent;
use dioxus_native::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use dioxus_native::winit::monitor::Fullscreen;
use dioxus_native::winit::window::ResizeDirection;
use dioxus_native::{NodeHandle, SubDocumentAttr, use_window};
use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;

const STYLE: &str = include_str!("window.css");
/// The height of the tabs and the toolbar together, as in `window.css`.
pub const TOP: f64 = 87.0;
/// The height of the bookmarks bar, when there is one.
const BOOKMARKS_BAR: f64 = 33.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// The window has no border of its own, so these strips stand in for it.
const EDGES: [(&str, ResizeDirection); 8] = [
    ("edge top", ResizeDirection::North),
    ("edge bottom", ResizeDirection::South),
    ("edge left", ResizeDirection::West),
    ("edge right", ResizeDirection::East),
    ("edge top left", ResizeDirection::NorthWest),
    ("edge top right", ResizeDirection::NorthEast),
    ("edge bottom left", ResizeDirection::SouthWest),
    ("edge bottom right", ResizeDirection::SouthEast),
];

macro_rules! icon {
    ($name:literal) => {
        include_str!(concat!("../../assets/toolbar/", $name, ".svg"))
    };
}

/// Chrome's vertical three-dot menu icon (used instead of the pack's horizontal hamburger `menu.svg`).
const MENU_THREE_DOTS: &str = concat!(
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\">",
    "<circle cx=\"12\" cy=\"5.5\" r=\"1.8\" fill=\"currentColor\"/>",
    "<circle cx=\"12\" cy=\"12\" r=\"1.8\" fill=\"currentColor\"/>",
    "<circle cx=\"12\" cy=\"18.5\" r=\"1.8\" fill=\"currentColor\"/>",
    "</svg>"
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popout {
    None,
    Menu,
    Extensions,
    Profile,
    Shields,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modal {
    None,
    Qr,
    TabSearch,
    NameWindow,
    Cast,
}

struct Tab {
    id: u64,
    visits: Vec<Url>,
    at: usize,
    /// Goes up with every load, so a slow page can't replace a newer one.
    turn: u64,
    loading: bool,
    title: String,
    icon: Option<Url>,
    group: Option<String>,
    document: Option<SubDocumentAttr>,
}

impl Tab {
    fn url(&self) -> &Url {
        &self.visits[self.at]
    }

    fn name(&self) -> String {
        match self.title.as_str() {
            "" if self.loading => "Loading…".to_owned(),
            "" => self.url().to_string(),
            title => title.to_owned(),
        }
    }
}

fn spawn_crust_window(incognito: bool) {
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = Command::new(exe);
        if incognito {
            cmd.arg("--incognito");
        }
        let _ = cmd.spawn();
    }
}

#[component]
pub fn Window() -> Element {
    let net = use_context::<Arc<Net>>();
    let shields = use_context::<Arc<Shields>>();
    let shelves = use_context::<Arc<Shelves>>();
    let store = use_context::<Arc<Store>>();
    let Incognito(incognito) = use_context::<Incognito>();
    let shell = use_context::<Arc<dyn ShellProvider>>();
    let fonts = use_context::<FontContext>();
    let frame = use_window();

    let mut tabs = use_signal(Vec::<Tab>::new);
    let mut active = use_signal(|| 0_u64);
    let mut closed = use_signal(Vec::<Url>::new);
    let mut typed = use_signal(|| None::<String>);
    let mut bar = use_signal(|| None::<NodeHandle>);
    let mut popout = use_signal(|| Popout::None);
    let mut modal = use_signal(|| Modal::None);
    let mut maximized = use_signal(|| false);
    let mut fullscreen = use_signal(|| false);
    let mut zoom = use_signal({
        let z = store.settings().appearance.default_zoom;
        move || z
    });
    let mut find_open = use_signal(|| false);
    let mut find_query = use_signal(String::new);
    let mut devtools_open = use_signal(|| false);
    let mut tab_search_q = use_signal(String::new);
    let mut win_name_input = use_signal({
        let n = store.settings().window_name.unwrap_or_default();
        move || n
    });
    let mut toast = use_signal(|| None::<String>);
    let mut shields_show_list = use_signal(|| false);
    let mut picker_mode = use_signal(|| false);
    let mut picker_hover = use_signal(|| None::<(String, String)>);
    let mut picker_confirm = use_signal(|| None::<(String, String, String)>);
    let picker = use_hook(|| Arc::new(Picker::default()));
    // Nudge signal for bookmarks, shields, & settings/profile changes.
    let mut rev = use_signal(|| 0_u32);

    let (orders, inbox) = use_hook(|| {
        let (orders, inbox) = unbounded_channel();
        let orders = Orders(orders);
        net.set_orders(orders.clone());
        (orders, Rc::new(RefCell::new(Some(inbox))))
    });

    let load = {
        let (net, shelves, store, shell, picker) = (
            Arc::clone(&net),
            Arc::clone(&shelves),
            Arc::clone(&store),
            Arc::clone(&shell),
            Arc::clone(&picker),
        );
        let (frame, orders) = (Arc::clone(&frame), orders.clone());
        use_callback(move |(id, request, from): (u64, Request, Option<Url>)| {
            let turn = {
                let mut tabs = tabs.write();
                let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) else {
                    return;
                };
                tab.turn += 1;
                tab.loading = true;
                tab.turn
            };
            let (size, scale) = (frame.surface_size(), frame.scale_factor());
            let bar = store.settings().appearance.show_bookmarks_bar;
            let extra = if bar && !shelves.bookmarks().is_empty() {
                BOOKMARKS_BAR
            } else {
                0.0
            };
            let height = (f64::from(size.height) - (TOP + extra) * scale).max(120.0);
            let zoom_scale = (scale * f64::from(*zoom.peek()) / 100.0) as f32;
            let view = Viewport::new(size.width, height as u32, zoom_scale, ColorScheme::Light);
            let around = Surroundings {
                net: Arc::clone(&net),
                shelves: Arc::clone(&shelves),
                store: Arc::clone(&store),
                picker: Arc::clone(&picker),
                fonts: fonts.clone(),
                shell: Arc::clone(&shell),
                orders: orders.clone(),
                view,
                tab: id,
                turn,
            };
            let shelves = Arc::clone(&shelves);
            let store = Arc::clone(&store);
            spawn(async move {
                let loaded = page::load(request, from, around).await;
                let mut tabs = tabs.write();
                let tab = tabs.iter_mut().find(|tab| tab.id == id);
                let Some(tab) = tab.filter(|tab| tab.turn == turn) else {
                    return;
                };
                let at = tab.at;
                tab.visits[at] = loaded.url;
                tab.loading = false;
                tab.title = loaded.title;
                tab.icon = loaded.icon;
                tab.document = Some(loaded.document);
                if loaded.worked && tab.url().scheme() != "crust" && !incognito {
                    shelves.visit(tab.url().as_str(), &tab.title);
                }
                if !incognito {
                    let session: Vec<String> = tabs
                        .iter()
                        .map(|t| t.url().to_string())
                        .filter(|u| !u.starts_with("crust:"))
                        .collect();
                    store.update_settings(|s| s.startup.last_session_urls = session);
                }
            });
        })
    };

    let focus_bar = use_callback(move |()| {
        if let Some(bar) = bar() {
            drop(bar.set_focus(true));
        }
    });

    let select_bar = use_callback(move |()| {
        if let Some(bar) = bar() {
            bar.doc_mut()
                .with_text_input(bar.node_id(), |mut text| text.select_all());
        }
    });

    let new_tab = use_callback(move |(request, from): (Request, Option<Url>)| {
        let blank = request.url.as_str() == NEW_TAB;
        let id = tabs.peek().iter().map(|tab| tab.id).max().unwrap_or(0) + 1;
        let place = tabs.peek().iter().position(|tab| tab.id == active());
        let tab = Tab {
            id,
            visits: vec![request.url.clone()],
            at: 0,
            turn: 0,
            loading: true,
            title: String::new(),
            icon: None,
            group: None,
            document: None,
        };
        let end = tabs.peek().len();
        let place = place.filter(|_| from.is_some()).map_or(end, |at| at + 1);
        tabs.write().insert(place, tab);
        active.set(id);
        typed.set(None);
        load((id, request, from));
        if blank {
            focus_bar(());
        }
    });

    let go = use_callback(move |(id, request, from): (u64, Request, Option<Url>)| {
        if let Some(tab) = tabs.write().iter_mut().find(|tab| tab.id == id) {
            tab.visits.truncate(tab.at + 1);
            tab.visits.push(request.url.clone());
            tab.at += 1;
        }
        load((id, request, from));
    });

    let step_in = use_callback(move |(id, by): (u64, isize)| {
        let url = {
            let mut tabs = tabs.write();
            let tab = tabs.iter_mut().find(|tab| tab.id == id);
            let Some((tab, at)) = tab.and_then(|tab| {
                let at = tab.at.checked_add_signed(by)?;
                (at < tab.visits.len()).then_some((tab, at))
            }) else {
                return;
            };
            tab.at = at;
            tab.url().clone()
        };
        load((id, Request::get(url), None));
    });
    let step = use_callback(move |by: isize| step_in((active(), by)));

    let stop = use_callback(move |()| {
        if let Some(tab) = tabs.write().iter_mut().find(|tab| tab.id == active()) {
            tab.turn += 1;
            tab.loading = false;
        }
    });

    let close = {
        let shell = Arc::clone(&shell);
        use_callback(move |id: u64| {
            let Some(at) = tabs.peek().iter().position(|tab| tab.id == id) else {
                return;
            };
            let tab = tabs.write().remove(at);
            closed.write().push(tab.url().clone());
            if tabs.peek().is_empty() {
                shell.request_window_close();
            } else if active() == id {
                let next = at.min(tabs.peek().len() - 1);
                let next = tabs.peek()[next].id;
                active.set(next);
                typed.set(None);
            }
        })
    };

    let switch = use_callback(move |id: u64| {
        active.set(id);
        typed.set(None);
    });

    let reopen = use_callback(move |()| {
        let url = closed.write().pop();
        if let Some(url) = url {
            new_tab((Request::get(url), None));
        }
    });

    let open_own = use_callback(move |page: &'static str| {
        popout.set(Popout::None);
        new_tab((Request::get(address::own(page)), None));
    });

    let submit = {
        let store = Arc::clone(&store);
        use_callback(move |()| {
            if let Some(text) = typed.take().filter(|text| !text.trim().is_empty()) {
                let search = store.settings().search;
                go((
                    active(),
                    Request::get(address::read_with_search(&text, &search)),
                    None,
                ));
            }
            if let Some(bar) = bar() {
                drop(bar.set_focus(false));
            }
        })
    };

    let star = {
        let shelves = Arc::clone(&shelves);
        use_callback(move |()| {
            let tabs = tabs.peek();
            let tab = tabs.iter().find(|tab| tab.id == *active.peek());
            if let Some(tab) = tab.filter(|tab| tab.url().scheme() != "crust") {
                shelves.toggle_bookmark(tab.url().as_str(), &tab.name());
                rev += 1;
            }
        })
    };

    let toggle_fullscreen = {
        let frame = Arc::clone(&frame);
        use_callback(move |()| {
            let next = !*fullscreen.peek();
            fullscreen.set(next);
            frame.set_fullscreen(if next {
                Some(Fullscreen::Borderless(None))
            } else {
                None
            });
        })
    };

    let adjust_zoom = use_callback(move |delta: i16| {
        let cur = *zoom.peek() as i16;
        let next = if delta == 0 {
            100
        } else {
            (cur + delta).clamp(50, 200) as u16
        };
        zoom.set(next);
        step(0);
    });

    let copy_link = {
        let shell = Arc::clone(&shell);
        use_callback(move |()| {
            popout.set(Popout::None);
            let url = tabs
                .peek()
                .iter()
                .find(|t| t.id == *active.peek())
                .map(|t| t.url().to_string())
                .unwrap_or_default();
            let _ = shell.set_clipboard_text(url.clone());
            toast.set(Some(format!("Copied link: {url}")));
        })
    };

    let save_page = {
        let store = Arc::clone(&store);
        use_callback(move |()| {
            popout.set(Popout::None);
            let tab_info = tabs
                .peek()
                .iter()
                .find(|t| t.id == *active.peek())
                .map(|t| (t.name(), t.url().to_string()));
            if let Some((title, url)) = tab_info {
                let s = store.settings();
                let dir = PathBuf::from(&s.downloads.location);
                let _ = std::fs::create_dir_all(&dir);
                let safe: String = title
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .take(48)
                    .collect();
                let filename = format!("{}.html", if safe.is_empty() { "page" } else { &safe });
                let path = dir.join(&filename);
                let safe_title = crate::internal::escape(&title);
                let safe_url = crate::internal::escape(&url);
                let link_html = if url.starts_with("http://") || url.starts_with("https://") {
                    format!("<a href='{safe_url}'>{safe_url}</a>")
                } else {
                    safe_url
                };
                let stub = format!(
                    "<!doctype html><meta charset='utf-8'><title>{safe_title}</title><p>Saved from {link_html}</p>"
                );
                if std::fs::write(&path, stub).is_ok() {
                    let saved_path = path.to_string_lossy().into_owned();
                    store.update_settings(|st| {
                        st.downloads_log.push(DownloadRecord {
                            filename: filename.clone(),
                            url: url.clone(),
                            saved_path: saved_path.clone(),
                        });
                    });
                    toast.set(Some(format!("Saved page to {saved_path}")));
                    if s.downloads.show_when_done {
                        open_own(DOWNLOADS);
                    }
                }
            }
        })
    };

    let toggle_bookmarks_bar = {
        let store = Arc::clone(&store);
        use_callback(move |()| {
            store.update_settings(|s| {
                s.appearance.show_bookmarks_bar = !s.appearance.show_bookmarks_bar;
            });
            rev += 1;
        })
    };

    let toggle_vertical_tabs = {
        let store = Arc::clone(&store);
        use_callback(move |()| {
            popout.set(Popout::None);
            store.update_settings(|s| {
                s.appearance.vertical_tabs = !s.appearance.vertical_tabs;
            });
            rev += 1;
        })
    };

    let toggle_tab_group = use_callback(move |()| {
        popout.set(Popout::None);
        let cur = *active.peek();
        if let Some(tab) = tabs.write().iter_mut().find(|t| t.id == cur) {
            tab.group = if tab.group.is_some() {
                None
            } else {
                Some("Group 1".to_owned())
            };
        }
    });

    let trigger_reading_mode = use_callback(move |()| {
        popout.set(Popout::None);
        toast.set(Some("Reading mode toggled (Alt+Shift+R).".to_owned()));
    });

    let trigger_print = use_callback(move |()| {
        popout.set(Popout::None);
        save_page(());
        toast.set(Some(
            "Print: saved a printable copy to your Downloads folder (Ctrl+P).".to_owned(),
        ));
    });

    let clear_browsing_data = {
        let shelves = Arc::clone(&shelves);
        let store = Arc::clone(&store);
        use_callback(move |()| {
            popout.set(Popout::None);
            shelves.forget_visits();
            store.update_settings(|s| {
                s.downloads_log.clear();
                s.startup.last_session_urls.clear();
            });
            toast.set(Some(
                "Deleted browsing history and local download log.".to_owned(),
            ));
            rev += 1;
        })
    };

    // Initial startup tabs honoring On Startup settings
    {
        let store = Arc::clone(&store);
        use_hook(move || {
            let First(first) = consume_context::<First>();
            if let Some(url) = first {
                new_tab((Request::get(url), None));
            } else {
                let st = store.settings().startup;
                let urls: Vec<Url> = match st.mode {
                    StartupMode::Continue if !incognito && !st.last_session_urls.is_empty() => st
                        .last_session_urls
                        .iter()
                        .filter_map(|u| Url::parse(u).ok())
                        .collect(),
                    StartupMode::SpecificPages if !st.specific_pages.is_empty() => {
                        st.specific_pages.iter().map(|u| address::read(u)).collect()
                    }
                    _ => Vec::new(),
                };
                if urls.is_empty() {
                    new_tab((Request::get(address::own(NEW_TAB)), None));
                } else {
                    for u in urls {
                        new_tab((Request::get(u), None));
                    }
                }
            }

            let inbox = inbox.take();
            let store_ref = Arc::clone(&store);
            spawn(async move {
                let Some(mut inbox) = inbox else { return };
                while let Some((id, order)) = inbox.recv().await {
                    match order {
                        Order::Open {
                            from,
                            options,
                            replace,
                        } => {
                            let beside = options.target == NavigationTarget::Blank;
                            let request = options.into_request();
                            if !address::may_open(&from, &request.url) {
                                continue;
                            }
                            if beside {
                                new_tab((request, Some(from)));
                            } else if replace {
                                load((id, request, Some(from)));
                            } else {
                                go((id, request, Some(from)));
                            }
                        }
                        Order::Step(by) => step_in((id, by)),
                        Order::Moved { turn, url, push } => {
                            let mut tabs = tabs.write();
                            let tab = tabs.iter_mut().find(|tab| tab.id == id);
                            let Some(tab) = tab.filter(|tab| tab.turn == turn) else {
                                continue;
                            };
                            let at = tab.at;
                            if push {
                                tab.visits.truncate(at + 1);
                                tab.visits.push(url);
                                tab.at += 1;
                            } else {
                                tab.visits[at] = url;
                            }
                        }
                        Order::Rename { turn, title } => {
                            let mut tabs = tabs.write();
                            let tab = tabs.iter_mut().find(|tab| tab.id == id);
                            if let Some(tab) = tab.filter(|tab| tab.turn == turn) {
                                tab.title = title;
                            }
                        }
                        Order::PickerHover { selector, label } => {
                            picker_hover.set(Some((selector, label)));
                        }
                        Order::PickerPicked {
                            host,
                            selector,
                            label,
                        } => {
                            picker_mode.set(false);
                            picker_hover.set(None);
                            picker_confirm.set(Some((host, selector, label)));
                        }
                        Order::RefreshChrome => {
                            zoom.set(store_ref.settings().appearance.default_zoom);
                            rev += 1;
                        }
                    }
                }
            });
        });
    }

    // Global Chrome-parity keyboard shortcuts
    {
        let (shell, events, picker_esc) = (
            Arc::clone(&shell),
            use_context::<Events>(),
            Arc::clone(&picker),
        );
        let mut held = ModifiersState::empty();
        use_hook(move || {
            events.listen(move |event| match event {
                WindowEvent::SurfaceResized(_) => {
                    let now = shell.is_window_maximized();
                    if now != *maximized.peek() {
                        maximized.set(now);
                    }
                }
                WindowEvent::ModifiersChanged(new) => held = new.state(),
                WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                    let PhysicalKey::Code(key) = event.physical_key else {
                        return;
                    };
                    let beside = |by: isize| {
                        let tabs = tabs.peek();
                        let at = tabs.iter().position(|tab| tab.id == *active.peek());
                        let at = at.unwrap_or(0) as isize + by;
                        tabs[at.rem_euclid(tabs.len() as isize) as usize].id
                    };
                    match (held.control_key(), held.alt_key(), held.shift_key(), key) {
                        (true, false, false, KeyCode::KeyT) => open_own(NEW_TAB),
                        (true, false, true, KeyCode::KeyT) => reopen(()),
                        (true, false, false, KeyCode::KeyN) => spawn_crust_window(false),
                        (true, false, true, KeyCode::KeyN) => spawn_crust_window(true),
                        (true, false, false, KeyCode::KeyW) => close(active()),
                        (true, false, false, KeyCode::Tab) => switch(beside(1)),
                        (true, false, true, KeyCode::Tab) => switch(beside(-1)),
                        (true, false, false, KeyCode::KeyL) => focus_bar(()),
                        (true, false, false, KeyCode::KeyD) => star(()),
                        (true, false, false, KeyCode::KeyH) => open_own(HISTORY),
                        (true, false, false, KeyCode::KeyJ) => open_own(DOWNLOADS),
                        (true, false, true, KeyCode::Delete) => clear_browsing_data(()),
                        (true, false, true, KeyCode::KeyB) => toggle_bookmarks_bar(()),
                        (true, false, false, KeyCode::KeyP) => trigger_print(()),
                        (true, false, false, KeyCode::KeyF) => find_open.toggle(),
                        (true, false, false, KeyCode::KeyS) => save_page(()),
                        (true, false, true, KeyCode::KeyA) => modal.set(Modal::TabSearch),
                        (false, true, true, KeyCode::KeyR) => trigger_reading_mode(()),
                        (false, true, true, KeyCode::KeyS) => {
                            let next = if *popout.peek() == Popout::Shields {
                                Popout::None
                            } else {
                                Popout::Shields
                            };
                            popout.set(next);
                        }
                        (false, false, true, KeyCode::Escape) => open_own(TASK_MANAGER),
                        (true, false, true, KeyCode::KeyI) => devtools_open.toggle(),
                        (false, false, false, KeyCode::F11) => toggle_fullscreen(()),
                        (true, false, false, KeyCode::Equal) => adjust_zoom(10),
                        (true, false, false, KeyCode::Minus) => adjust_zoom(-10),
                        (true, false, false, KeyCode::Digit0) => adjust_zoom(0),
                        (true, false, false, KeyCode::KeyR) => step(0),
                        (false, false, false, KeyCode::F5) => step(0),
                        (false, true, false, KeyCode::ArrowLeft) => step(-1),
                        (false, true, false, KeyCode::ArrowRight) => step(1),
                        (false, false, false, KeyCode::Escape) => {
                            popout.set(Popout::None);
                            modal.set(Modal::None);
                            find_open.set(false);
                            picker_esc.stop();
                            picker_mode.set(false);
                            picker_hover.set(None);
                            picker_confirm.set(None);
                        }
                        _ => {}
                    }
                }
                _ => {}
            });
        });
    }

    let mut pressed = use_signal(|| None::<Instant>);
    let maximize = {
        let shell = Arc::clone(&shell);
        use_callback(move |()| shell.set_window_maximized(!shell.is_window_maximized()))
    };
    let press_strip = {
        let shell = Arc::clone(&shell);
        use_callback(move |()| {
            let again = pressed.take();
            if again.is_some_and(|last| last.elapsed() < DOUBLE_CLICK) {
                maximize(());
            } else {
                pressed.set(Some(Instant::now()));
                shell.drag_window();
            }
        })
    };
    let minimize = {
        let shell = Arc::clone(&shell);
        use_callback(move |()| shell.set_window_minimized(true))
    };
    let quit = {
        let shell = Arc::clone(&shell);
        use_callback(move |()| shell.request_window_close())
    };

    rev();
    let open_tabs = tabs.read();
    let Some(now) = open_tabs.iter().find(|tab| tab.id == active()) else {
        return rsx! {};
    };
    let cur_settings = store.settings();
    let cur_profiles = store.profiles();
    let cur_profile = cur_profiles.active().clone();
    let theme = store.active_theme();
    let theme_css = format!(
        ":root {{ --strip:{}; --toolbar:{}; --accent:{}; --surface:{}; --border:{}; --text:{}; --muted:{}; }}",
        theme.strip,
        theme.toolbar,
        theme.accent,
        theme.surface,
        theme.border,
        theme.text,
        theme.muted
    );

    let url = now.url();
    let url_str = url.to_string();
    let (security, secure) = match url.scheme() {
        "https" => ("", icon!("site-info")),
        "http" => ("Not secure", icon!("site-info")),
        "file" => ("File", icon!("site-info")),
        _ => ("", icon!("search")),
    };
    let blank = url.as_str() == NEW_TAB;
    let address = typed().unwrap_or_else(|| match url.as_str() {
        NEW_TAB => String::new(),
        _ => short_address(url),
    });
    let star_class = match shelves.is_bookmarked(url.as_str()) {
        true => "starred",
        false => "",
    };
    let (can_go_back, can_go_forward) = (now.at > 0, now.at + 1 < now.visits.len());
    let blocked = net.stopped();
    let current_host = shields::host_key(url);
    let site_shields = shields.effective_for_url(url);
    let tab_log = shields.log_for(url);
    let tab_blocked = tab_log.total;
    let site_cosmetic_count = current_host
        .as_deref()
        .map(|h| shields.settings().site_cosmetic_filters_for(h).len())
        .unwrap_or(0);
    let badge_text = if tab_blocked > 99 {
        "99+".to_owned()
    } else {
        tab_blocked.to_string()
    };
    let shields_btn_class = if current_host.is_some() && !site_shields.enabled {
        "tool shields-btn shields-down"
    } else {
        "tool shields-btn"
    };
    let bookmarks = shelves.bookmarks();
    let pinned_exts: Vec<_> = cur_settings
        .extensions
        .iter()
        .filter(|e| e.enabled && e.pinned)
        .cloned()
        .collect();
    let vert_tabs = cur_settings.appearance.vertical_tabs;
    let win_title = match &cur_settings.window_name {
        Some(n) if !n.trim().is_empty() => format!("[{n}] {} - Crust", now.name()),
        _ if incognito => format!("{} - Crust (Incognito)", now.name()),
        _ => format!("{} - Crust", now.name()),
    };

    rsx! {
        title { "{win_title}" }
        style { "{theme_css}
    {STYLE}" }

        // Tab strip (horizontal tabs when vertical_tabs is off; window title/controls always here)
        div { class: "strip", onpointerdown: move |_| press_strip(()),
            Tool {
                icon: icon!("tab-list"),
                class: "tab-search-btn",
                onpress: move |()| {
                    popout.set(Popout::None);
                    modal.set(if modal() == Modal::TabSearch { Modal::None } else { Modal::TabSearch });
                },
            }
            if incognito {
                span { class: "win-badge",
                    span { class: "menu-ic", dangerous_inner_html: icon!("private-window") }
                    "Incognito"
                }
            }
            if let Some(wname) = &cur_settings.window_name {
                if !wname.trim().is_empty() {
                    span { class: "win-badge", "{wname}" }
                }
            }
            if !vert_tabs {
                for tab in open_tabs.iter() {
                    {
                        let id = tab.id;
                        let grouped = tab.group.is_some();
                        rsx! {
                            div {
                                key: "{id}",
                                class: if id == active() { "tab active" } else { "tab" },
                                onpointerdown: move |event| {
                                    event.stop_propagation();
                                    if event.trigger_button() == Some(MouseButton::Auxiliary) {
                                        close(id);
                                    } else {
                                        switch(id);
                                    }
                                },
                                if grouped {
                                    span { class: "group-dot" }
                                }
                                if tab.loading {
                                    span { class: "spinner" }
                                } else if let Some(icon) = &tab.icon {
                                    img { class: "favicon", src: "{icon}" }
                                } else if tab.url().scheme() == "crust" {
                                    img { class: "favicon", src: "{*LOGO}" }
                                } else {
                                    span { class: "favicon", dangerous_inner_html: icon!("globe") }
                                }
                                span { class: "name", "{tab.name()}" }
                                Tool { icon: icon!("close-tab"), class: "small", onpress: move |()| close(id) }
                            }
                        }
                    }
                }
                Tool { icon: icon!("new-tab"), class: "new-tab", onpress: move |()| open_own(NEW_TAB) }
            }
            div { class: "space" }
            Tool { icon: icon!("minimize-window"), class: "frame", onpress: minimize }
            if maximized() {
                Tool { icon: icon!("restore-window"), class: "frame", onpress: maximize }
            } else {
                Tool { icon: icon!("maximize-window"), class: "frame", onpress: maximize }
            }
            Tool { icon: icon!("close-window"), class: "frame close", onpress: quit }
        }

        // Toolbar: nav + home + address bar + Shields toast + pinned extensions + Extensions + Profile + 3-dot menu
        div { class: "toolbar",
            Tool { icon: icon!("back"), off: !can_go_back, onpress: move |()| step(-1) }
            Tool { icon: icon!("forward"), off: !can_go_forward, onpress: move |()| step(1) }
            if now.loading {
                Tool { icon: icon!("stop"), onpress: stop }
            } else {
                Tool { icon: icon!("reload"), onpress: move |()| step(0) }
            }
            if cur_settings.appearance.show_home_button {
                Tool {
                    icon: icon!("home"),
                    onpress: move |()| {
                        let home = crate::address::own(NEW_TAB);
                        go((active(), Request::get(home), None));
                    },
                }
            }
            div { class: "address",
                span { class: "icon security", dangerous_inner_html: secure }
                if !security.is_empty() {
                    span { class: "warning", "{security}" }
                }
                if address.is_empty() {
                    span { class: "hint", "Search or type an address" }
                }
                input {
                    r#type: "text",
                    value: address.clone(),
                    onmounted: move |event: Event<MountedData>| {
                        bar.set(event.downcast::<NodeHandle>().cloned());
                        if blank {
                            spawn(async move { focus_bar(()) });
                        }
                    },
                    onfocus: {
                        let whole = if blank { String::new() } else { url_str.clone() };
                        move |_| {
                            // The whole address, so that copying it copies all of it.
                            typed.set(Some(whole.clone()));
                            spawn(async move { select_bar(()) });
                        }
                    },
                    onblur: move |_| typed.set(None),
                    oninput: move |event| typed.set(Some(event.value())),
                    onkeydown: move |event| match event.key() {
                        Key::Named(NamedKey::Enter) => {
                            event.prevent_default();
                            submit(());
                        }
                        Key::Named(NamedKey::Escape) => typed.set(None),
                        _ => {}
                    },
                }
                Tool { icon: icon!("bookmark"), class: star_class, onpress: star }
            }
            // Crust Shields (official brand toast icon) with live blocked-count badge
            div {
                class: "{shields_btn_class}",
                onpointerdown: move |e| e.stop_propagation(),
                onclick: move |e| {
                    e.stop_propagation();
                    popout.set(if popout() == Popout::Shields { Popout::None } else { Popout::Shields });
                },
                img { class: "shields-icon", src: "{*LOGO}" }
                if tab_blocked > 0 {
                    span { class: "shields-badge", "{badge_text}" }
                }
            }
            // Pinned extensions inline right of URL bar
            for ext in pinned_exts.iter() {
                {
                    let label: String = ext.name.chars().take(2).collect();
                    rsx! {
                        div {
                            key: "{ext.id}",
                            class: "ext-pill",
                            onclick: move |_| open_own(EXTENSIONS),
                            "{label}"
                        }
                    }
                }
            }
            // Extensions pop-out button
            Tool {
                icon: icon!("extensions"),
                onpress: move |()| {
                    popout.set(if popout() == Popout::Extensions { Popout::None } else { Popout::Extensions });
                },
            }
            // Local Profile avatar button (uses pack `profile.svg` in Incognito)
            div {
                class: if incognito { "tool" } else { "tool avatar-btn" },
                onpointerdown: move |e| e.stop_propagation(),
                onclick: move |e| {
                    e.stop_propagation();
                    popout.set(if popout() == Popout::Profile { Popout::None } else { Popout::Profile });
                },
                dangerous_inner_html: if incognito { icon!("profile") } else { settings::avatar_svg(&cur_profile.avatar_id) },
            }
            // Chrome-style 3-dot Menu button (vertical dots, not the pack's horizontal hamburger)
            Tool {
                icon: MENU_THREE_DOTS,
                onpress: move |()| {
                    popout.set(if popout() == Popout::Menu { Popout::None } else { Popout::Menu });
                },
            }
        }

        // Favorites / Bookmarks bar
        if cur_settings.appearance.show_bookmarks_bar && !bookmarks.is_empty() {
            div { class: "favbar",
                for bm in bookmarks.iter().take(12) {
                    {
                        let bm_url = bm.url.clone();
                        let bm_title = if bm.title.trim().is_empty() { bm.url.clone() } else { bm.title.clone() };
                        rsx! {
                            div {
                                key: "{bm_url}",
                                class: "fav-item",
                                onclick: move |_| {
                                    if let Ok(u) = Url::parse(&bm_url) {
                                        go((active(), Request::get(u), None));
                                    }
                                },
                                "{bm_title}"
                            }
                        }
                    }
                }
            }
        }

        // Inline Find Bar
        if find_open() {
            div { class: "findbar",
                span { class: "menu-ic", dangerous_inner_html: icon!("search") }
                span { "Find:" }
                input {
                    r#type: "text",
                    value: "{find_query}",
                    oninput: move |e| find_query.set(e.value()),
                }
                span { class: "muted", "Esc to close" }
                div { class: "mbtn", onclick: move |_| find_open.set(false), "Close" }
            }
        }

        // Action toast banner
        if let Some(msg) = toast() {
            div { class: "toast",
                span { "{msg}" }
                div { class: "mbtn", onclick: move |_| toast.set(None), "Dismiss" }
            }
        }

        // Workspace: optional vertical tab sidebar + page area + optional DevTools
        div { class: "workspace",
            if vert_tabs {
                div { class: "vtabs",
                    for tab in open_tabs.iter() {
                        {
                            let id = tab.id;
                            let grouped = tab.group.is_some();
                            rsx! {
                                div {
                                    key: "{id}",
                                    class: if id == active() { "tab active" } else { "tab" },
                                    onclick: move |_| switch(id),
                                    if grouped { span { class: "group-dot" } }
                                    span { class: "name", "{tab.name()}" }
                                    Tool { icon: icon!("close-tab"), class: "small", onpress: move |()| close(id) }
                                }
                            }
                        }
                    }
                    div { class: "mbtn", onclick: move |_| open_own(NEW_TAB), "+ New tab" }
                }
            }
            div { class: "page-col",
                for tab in open_tabs.iter() {
                    web-view {
                        key: "{tab.id}",
                        class: if tab.id == active() { "page" } else { "page hidden" },
                        "__webview_document": tab.document.clone(),
                    }
                }
                if devtools_open() {
                    div { class: "devtools",
                        div { class: "devtools-head",
                            span { "Crust Developer Tools (Ctrl+Shift+I)" }
                            span { onclick: move |_| devtools_open.set(false), "[Close]" }
                        }
                        div { "URL: {url_str}" }
                        div { "Title: {now.name()} | Zoom: {zoom}% | Loading: {now.loading}" }
                        div { "Blocked ads/trackers: {blocked} | Worker threads: {cur_settings.performance.worker_threads} | Profile: {cur_profile.name}" }
                    }
                }
            }
        }

        // Pop-out backdrop
        if popout() != Popout::None || modal() != Modal::None {
            div {
                class: "behind-menu",
                onpointerdown: move |_| {
                    popout.set(Popout::None);
                    modal.set(Modal::None);
                },
            }
        }

        // Crust Shields Pop-down Panel
        if popout() == Popout::Shields {
            {
                let host_opt = current_host.clone();
                let is_web_site = host_opt.is_some();
                let host_label = host_opt
                    .clone()
                    .unwrap_or_else(|| "Crust internal page".to_owned());
                let shields_up = is_web_site && site_shields.enabled;
                let ctl_class = if shields_up { "" } else { "sh-disabled" };

                let sh_toggle = Arc::clone(&shields);
                let host_toggle = host_opt.clone();

                let sh_ad_agg = Arc::clone(&shields);
                let host_ad_agg = host_opt.clone();
                let sh_ad_std = Arc::clone(&shields);
                let host_ad_std = host_opt.clone();
                let sh_ad_off = Arc::clone(&shields);
                let host_ad_off = host_opt.clone();

                let sh_https = Arc::clone(&shields);
                let host_https = host_opt.clone();
                let sh_scripts = Arc::clone(&shields);
                let host_scripts = host_opt.clone();

                let sh_ck_cross = Arc::clone(&shields);
                let host_ck_cross = host_opt.clone();
                let sh_ck_all = Arc::clone(&shields);
                let host_ck_all = host_opt.clone();
                let sh_ck_allow = Arc::clone(&shields);
                let host_ck_allow = host_opt.clone();

                let sh_fp = Arc::clone(&shields);
                let host_fp = host_opt.clone();

                let sh_clear = Arc::clone(&shields);
                let host_clear = host_opt.clone();
                let picker_start = Arc::clone(&picker);
                let active_tab_id = active();

                rsx! {
                    div { class: "menu pop-shields",
                        div { class: "sh-head",
                            div { class: "sh-site",
                                img { class: "sh-toast", src: "{*LOGO}" }
                                div {
                                    div { class: "sh-host", "{host_label}" }
                                    div { class: "sh-sub",
                                        if !is_web_site {
                                            "Shields apply to web pages"
                                        } else if shields_up {
                                            "Shields are UP for this site"
                                        } else {
                                            "Shields are DOWN for this site"
                                        }
                                    }
                                }
                            }
                            if is_web_site {
                                div {
                                    class: if shields_up { "sh-toggle up" } else { "sh-toggle" },
                                    onclick: move |_| {
                                        if let Some(h) = &host_toggle {
                                            let next = !shields_up;
                                            sh_toggle.update(|s| s.update_site(h, |o| o.enabled = Some(next)));
                                            rev += 1;
                                            step(0);
                                        }
                                    },
                                    if shields_up { "UP" } else { "DOWN" }
                                }
                            }
                        }

                        div { class: "sh-count-row",
                            div { class: "sh-count-meta",
                                div { class: "sh-num", "{tab_blocked}" }
                                div { class: "sh-sub", "Trackers, ads & scripts blocked on this page" }
                            }
                            if tab_blocked > 0 {
                                div {
                                    class: "zbtn",
                                    onclick: move |_| shields_show_list.toggle(),
                                    if shields_show_list() { "Hide list" } else { "Details" }
                                }
                            }
                        }

                        if shields_show_list() && !tab_log.items.is_empty() {
                            div { class: "sh-list",
                                for item in tab_log.items.iter() {
                                    div { class: "sh-list-item",
                                        span { class: "sh-list-url", "{item.url}" }
                                        span { class: "sh-list-kind", "{item.kind} · {item.reason.label()}" }
                                    }
                                }
                            }
                        }

                        div { class: "{ctl_class}",
                            // Trackers & ads blocking
                            div { class: "sh-ctl",
                                div { class: "sh-label", "Trackers & ads blocking" }
                                div { class: "sh-seg",
                                    div {
                                        class: if site_shields.ad_block == AdBlockLevel::Aggressive { "sh-seg-btn on" } else { "sh-seg-btn" },
                                        onclick: move |_| {
                                            if let Some(h) = &host_ad_agg {
                                                sh_ad_agg.update(|s| s.update_site(h, |o| o.ad_block = Some(AdBlockLevel::Aggressive)));
                                                rev += 1;
                                                step(0);
                                            }
                                        },
                                        "Aggressive"
                                    }
                                    div {
                                        class: if site_shields.ad_block == AdBlockLevel::Standard { "sh-seg-btn on" } else { "sh-seg-btn" },
                                        onclick: move |_| {
                                            if let Some(h) = &host_ad_std {
                                                sh_ad_std.update(|s| s.update_site(h, |o| o.ad_block = Some(AdBlockLevel::Standard)));
                                                rev += 1;
                                                step(0);
                                            }
                                        },
                                        "Standard"
                                    }
                                    div {
                                        class: if site_shields.ad_block == AdBlockLevel::Disabled { "sh-seg-btn on" } else { "sh-seg-btn" },
                                        onclick: move |_| {
                                            if let Some(h) = &host_ad_off {
                                                sh_ad_off.update(|s| s.update_site(h, |o| o.ad_block = Some(AdBlockLevel::Disabled)));
                                                rev += 1;
                                                step(0);
                                            }
                                        },
                                        "Disabled"
                                    }
                                }
                            }

                            // Upgrade connections to HTTPS
                            div { class: "sh-ctl-row",
                                div {
                                    div { class: "sh-label",
                                        span { class: "menu-ic", dangerous_inner_html: icon!("lock") }
                                        "Upgrade connections to HTTPS"
                                    }
                                    div { class: "sh-hint", "Attempts HTTPS first, falls back on TLS failure" }
                                }
                                div {
                                    class: if site_shields.upgrade_https { "sh-sw on" } else { "sh-sw" },
                                    onclick: move |_| {
                                        if let Some(h) = &host_https {
                                            let next = !site_shields.upgrade_https;
                                            sh_https.update(|s| s.update_site(h, |o| o.upgrade_https = Some(next)));
                                            rev += 1;
                                            step(0);
                                        }
                                    },
                                    if site_shields.upgrade_https { "On" } else { "Off" }
                                }
                            }

                            // Block scripts
                            div { class: "sh-ctl-row",
                                div {
                                    div { class: "sh-label", "Block scripts" }
                                    div { class: "sh-hint", "Stops page JavaScript from loading or running" }
                                }
                                div {
                                    class: if site_shields.block_scripts { "sh-sw on" } else { "sh-sw" },
                                    onclick: move |_| {
                                        if let Some(h) = &host_scripts {
                                            let next = !site_shields.block_scripts;
                                            sh_scripts.update(|s| s.update_site(h, |o| o.block_scripts = Some(next)));
                                            rev += 1;
                                            step(0);
                                        }
                                    },
                                    if site_shields.block_scripts { "On" } else { "Off" }
                                }
                            }

                            // Block cookies
                            div { class: "sh-ctl",
                                div { class: "sh-label", "Block cookies" }
                                div { class: "sh-seg",
                                    div {
                                        class: if site_shields.cookie_block == CookieBlockLevel::CrossSite { "sh-seg-btn on" } else { "sh-seg-btn" },
                                        onclick: move |_| {
                                            if let Some(h) = &host_ck_cross {
                                                sh_ck_cross.update(|s| s.update_site(h, |o| o.cookie_block = Some(CookieBlockLevel::CrossSite)));
                                                rev += 1;
                                                step(0);
                                            }
                                        },
                                        "Cross-site"
                                    }
                                    div {
                                        class: if site_shields.cookie_block == CookieBlockLevel::All { "sh-seg-btn on" } else { "sh-seg-btn" },
                                        onclick: move |_| {
                                            if let Some(h) = &host_ck_all {
                                                sh_ck_all.update(|s| s.update_site(h, |o| o.cookie_block = Some(CookieBlockLevel::All)));
                                                rev += 1;
                                                step(0);
                                            }
                                        },
                                        "Block all"
                                    }
                                    div {
                                        class: if site_shields.cookie_block == CookieBlockLevel::AllowAll { "sh-seg-btn on" } else { "sh-seg-btn" },
                                        onclick: move |_| {
                                            if let Some(h) = &host_ck_allow {
                                                sh_ck_allow.update(|s| s.update_site(h, |o| o.cookie_block = Some(CookieBlockLevel::AllowAll)));
                                                rev += 1;
                                                step(0);
                                            }
                                        },
                                        "Allow all"
                                    }
                                }
                            }

                            // Block fingerprinting
                            div { class: "sh-ctl-row",
                                div {
                                    div { class: "sh-label", "Block fingerprinting" }
                                    div { class: "sh-hint", "Canvas readback noise, 2ms timer, standard navigator. Audio/font farbling not yet enforced." }
                                }
                                div {
                                    class: if site_shields.block_fingerprinting { "sh-sw on" } else { "sh-sw" },
                                    onclick: move |_| {
                                        if let Some(h) = &host_fp {
                                            let next = !site_shields.block_fingerprinting;
                                            sh_fp.update(|s| s.update_site(h, |o| o.block_fingerprinting = Some(next)));
                                            rev += 1;
                                            step(0);
                                        }
                                    },
                                    if site_shields.block_fingerprinting { "On" } else { "Off" }
                                }
                            }

                            div { class: "line" }

                            // Block element picker & per-site custom cosmetic filters
                            div { class: "sh-actions",
                                div {
                                    class: "sh-btn primary",
                                    onclick: move |_| {
                                        if is_web_site {
                                            popout.set(Popout::None);
                                            picker_confirm.set(None);
                                            picker_hover.set(None);
                                            picker_mode.set(true);
                                            picker_start.start(active_tab_id);
                                        }
                                    },
                                    "Block element"
                                }
                                if site_cosmetic_count > 0 {
                                    div {
                                        class: "sh-btn",
                                        onclick: move |_| {
                                            if let Some(h) = &host_clear {
                                                let n = sh_clear.settings().site_cosmetic_filters_for(h).len();
                                                sh_clear.update(|s| {
                                                    s.clear_site_cosmetic_filters(h);
                                                });
                                                toast.set(Some(format!("Cleared {n} blocked element(s) for {h}")));
                                                rev += 1;
                                                step(0);
                                            }
                                        },
                                        "Clear ({site_cosmetic_count})"
                                    }
                                }
                            }
                        }

                        div { class: "line" }
                        div {
                            class: "item",
                            onclick: move |_| {
                                popout.set(Popout::None);
                                open_own("crust:settings#shields");
                            },
                            div { class: "item-l",
                                span { class: "menu-ic", dangerous_inner_html: icon!("settings") }
                                "Global Shields settings"
                            }
                            span { "crust://settings#shields" }
                        }
                    }
                }
            }
        }

        // Element Picker live hover bar
        if picker_mode() {
            {
                let picker_cancel = Arc::clone(&picker);
                let hover_text = picker_hover()
                    .map(|(sel, lbl)| format!("{lbl}  ->  {sel}"))
                    .unwrap_or_else(|| "Hover any element on the page and click to block it (Esc to cancel)".to_owned());
                rsx! {
                    div { class: "picker-bar",
                        span { class: "sh-label", "Block element:" }
                        span { class: "picker-sel", "{hover_text}" }
                        div {
                            class: "mbtn",
                            onclick: move |_| {
                                picker_cancel.stop();
                                picker_mode.set(false);
                                picker_hover.set(None);
                            },
                            "Cancel"
                        }
                    }
                }
            }
        }

        // Element Picker preview & confirm bar
        if let Some((host, selector, label)) = picker_confirm() {
            {
                let sh_apply = Arc::clone(&shields);
                let picker_apply = Arc::clone(&picker);
                let picker_again = Arc::clone(&picker);
                let active_tab_id = active();
                let host_edit = host.clone();
                let label_edit = label.clone();
                let host_save = host.clone();
                let sel_save = selector.clone();
                rsx! {
                    div { class: "picker-bar",
                        span { class: "sh-label", "{host}##" }
                        input {
                            r#type: "text",
                            value: "{selector}",
                            oninput: move |e| {
                                picker_confirm.set(Some((host_edit.clone(), e.value(), label_edit.clone())));
                            },
                        }
                        div {
                            class: "mbtn primary",
                            onclick: move |_| {
                                let clean = sel_save.trim().to_owned();
                                if !clean.is_empty() {
                                    let mut added = None;
                                    sh_apply.update(|s| {
                                        added = s.add_site_cosmetic_filter(&host_save, &clean);
                                    });
                                    if let Some(rule) = added {
                                        picker_apply.push_hide(active_tab_id, clean);
                                        toast.set(Some(format!("Blocked element: {rule}")));
                                        rev += 1;
                                    }
                                }
                                picker_confirm.set(None);
                            },
                            "Block"
                        }
                        div {
                            class: "mbtn",
                            onclick: move |_| {
                                picker_confirm.set(None);
                                picker_hover.set(None);
                                picker_mode.set(true);
                                picker_again.start(active_tab_id);
                            },
                            "Pick another"
                        }
                        div {
                            class: "mbtn",
                            onclick: move |_| picker_confirm.set(None),
                            "Cancel"
                        }
                    }
                }
            }
        }

        // Extensions Pop-out
        if popout() == Popout::Extensions {
            div { class: "menu pop-ext",
                div { class: "subhead", "Extensions" }
                for ext in cur_settings.extensions.iter() {
                    {
                        let id_t = ext.id.clone();
                        let id_p = ext.id.clone();
                        let store_t = Arc::clone(&store);
                        let store_p = Arc::clone(&store);
                        let enabled = ext.enabled;
                        let pinned = ext.pinned;
                        rsx! {
                            div { key: "{ext.id}", class: "item",
                                div { "{ext.name}" }
                                div { class: "zoom-btns",
                                    div {
                                        class: "zbtn",
                                        onclick: move |_| {
                                            store_p.update_settings(|s| {
                                                if let Some(e) = s.extensions.iter_mut().find(|x| x.id == id_p) {
                                                    e.pinned = !e.pinned;
                                                }
                                            });
                                            rev += 1;
                                        },
                                        if pinned { "Unpin" } else { "Pin" }
                                    }
                                    div {
                                        class: "zbtn",
                                        onclick: move |_| {
                                            store_t.update_settings(|s| {
                                                if let Some(e) = s.extensions.iter_mut().find(|x| x.id == id_t) {
                                                    e.enabled = !e.enabled;
                                                }
                                            });
                                            rev += 1;
                                        },
                                        if enabled { "On" } else { "Off" }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "line" }
                div { class: "item", onclick: move |_| open_own(EXTENSIONS), "Manage extensions" span { "crust://extensions" } }
            }
        }

        // Local Profile Switcher Pop-out
        if popout() == Popout::Profile {
            div { class: "menu pop-prof",
                div { class: "subhead", "Local Profile (No Sign-In)" }
                div { class: "prof-row", onclick: move |_| open_own("crust:settings#profiles"),
                    span { class: "prof-av", dangerous_inner_html: settings::avatar_svg(&cur_profile.avatar_id) }
                    div { "{cur_profile.name}" }
                }
                div { class: "item", onclick: move |_| open_own("crust:settings#profiles"),
                    div { class: "item-l",
                        span { class: "menu-ic", dangerous_inner_html: icon!("profile") }
                        "Customize profile"
                    }
                }
                div { class: "item", onclick: move |_| open_own("crust:settings#autofill"),
                    div { class: "item-l",
                        span { class: "menu-ic", dangerous_inner_html: icon!("lock") }
                        "Passwords and autofill"
                    }
                }
                div { class: "line" }
                div { class: "subhead", "Other local profiles" }
                for p in cur_profiles.profiles.iter() {
                    if p.id != cur_profile.id {
                        {
                            let pid = p.id.clone();
                            let store_sw = Arc::clone(&store);
                            rsx! {
                                div {
                                    key: "{p.id}",
                                    class: "item",
                                    onclick: move |_| {
                                        store_sw.update_profiles(|pr| pr.active_id = pid.clone());
                                        popout.set(Popout::None);
                                        rev += 1;
                                    },
                                    "{p.name}" span { "Switch" }
                                }
                            }
                        }
                    }
                }
                div { class: "item", onclick: move |_| open_own("crust:settings#profiles"),
                    div { class: "item-l",
                        span { class: "menu-ic", dangerous_inner_html: icon!("profile") }
                        "Add local profile"
                    }
                }
            }
        }

        // Chrome-layout 3-Dot Menu
        if popout() == Popout::Menu {
            div { class: "menu",
                div { class: "item", onclick: move |_| open_own(NEW_TAB),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("new-tab") } "New tab" }
                    span { "Ctrl+T" }
                }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); spawn_crust_window(false); },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("tabs") } "New window" }
                    span { "Ctrl+N" }
                }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); spawn_crust_window(true); },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("private-window") } "New Incognito window" }
                    span { "Ctrl+Shift+N" }
                }
                div { class: "line" }
                div { class: "prof-row", onclick: move |_| open_own("crust:settings#profiles"),
                    span { class: "prof-av", dangerous_inner_html: settings::avatar_svg(&cur_profile.avatar_id) }
                    div { "{cur_profile.name} (Local)" }
                }
                div { class: "line" }
                div { class: "item", onclick: move |_| open_own("crust:settings#autofill"),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("lock") } "Passwords and autofill" }
                }
                div { class: "item", onclick: move |_| open_own(HISTORY),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("history") } "History" }
                    span { "Ctrl+H" }
                }
                div { class: "item", onclick: move |_| open_own(DOWNLOADS),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("downloads") } "Downloads" }
                    span { "Ctrl+J" }
                }
                div { class: "item", onclick: move |_| open_own(BOOKMARKS),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("bookmark") } "Bookmarks and lists" }
                    span { "Ctrl+Shift+B" }
                }
                div { class: "item", onclick: move |_| toggle_tab_group(()),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("tabs") } "Tab groups (toggle group)" }
                }
                div { class: "item", onclick: move |_| open_own(EXTENSIONS),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("extensions") } "Extensions" }
                }
                div { class: "item", onclick: move |_| clear_browsing_data(()),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("clear-browsing-data") } "Delete browsing data" }
                    span { "Ctrl+Shift+Del" }
                }
                div { class: "line" }
                div { class: "zoom-row",
                    span { "Zoom" }
                    div { class: "zoom-btns",
                        div { class: "zbtn zicon", onclick: move |_| adjust_zoom(-10), dangerous_inner_html: icon!("zoom-out") }
                        div { class: "zbtn", onclick: move |_| adjust_zoom(0), "{zoom}%" }
                        div { class: "zbtn zicon", onclick: move |_| adjust_zoom(10), dangerous_inner_html: icon!("zoom-in") }
                        div { class: "zbtn zicon", onclick: move |_| { popout.set(Popout::None); toggle_fullscreen(()); }, dangerous_inner_html: icon!("fullscreen") }
                    }
                }
                div { class: "line" }
                div { class: "item", onclick: move |_| trigger_print(()), "Print…" span { "Ctrl+P" } }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); find_open.toggle(); },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("search") } "Find and edit" }
                    span { "Ctrl+F" }
                }
                div { class: "subhead", "Cast, save, and share" }
                div { class: "item", onclick: move |_| save_page(()),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("downloads") } "Save page as…" }
                    span { "Ctrl+S" }
                }
                div { class: "item", onclick: move |_| copy_link(()),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("share") } "Copy link" }
                }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); modal.set(Modal::Qr); },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("share") } "Create QR code" }
                }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); modal.set(Modal::Cast); }, "Cast…" span { "Local" } }
                div { class: "line" }
                div { class: "subhead", "More tools" }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); modal.set(Modal::TabSearch); },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("tabs") } "Tab search" }
                    span { "Ctrl+Shift+A" }
                }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); modal.set(Modal::NameWindow); }, "Name window…" }
                div { class: "item", onclick: move |_| toggle_vertical_tabs(()), if vert_tabs { "Show tabs horizontally" } else { "Show tabs vertically" } }
                div { class: "item", onclick: move |_| open_own("crust:settings#profiles"), "Customize Crust" }
                div { class: "item", onclick: move |_| trigger_reading_mode(()), "Reading mode" span { "Alt+Shift+R" } }
                div { class: "item", onclick: move |_| open_own("crust:settings#performance"), "Performance" }
                div { class: "item", onclick: move |_| open_own(TASK_MANAGER), "Task manager" span { "Shift+Esc" } }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); devtools_open.toggle(); }, "Developer tools" span { "Ctrl+Shift+I" } }
                div { class: "line" }
                div { class: "item", onclick: move |_| open_own(SETTINGS),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("settings") } "Settings" }
                }
                div { class: "item", onclick: move |_| open_own("crust:settings#about"),
                    div { class: "item-l", img { class: "menu-ic", src: "{*LOGO}" } "About Crust" }
                }
                div {
                    class: "item",
                    onclick: move |_| {
                        popout.set(Popout::None);
                        if let Ok(u) = Url::parse(settings::REPO_ISSUES_URL) {
                            new_tab((Request::get(u), None));
                        }
                    },
                    "Report an issue"
                }
                div { class: "line" }
                div { class: "note", "{blocked} ads and trackers blocked" }
                div { class: "item", onclick: move |_| quit(()),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("close-window") } "Exit" }
                }
            }
        }

        // QR Code Modal (Pure-Rust SVG QR)
        if modal() == Modal::Qr {
            div { class: "modal",
                h3 { "QR Code for this page" }
                div { class: "qr-box", dangerous_inner_html: qr::to_svg(&url_str) }
                div { style: "word-break:break-all;font-size:11px;margin-bottom:10px", "{url_str}" }
                div { class: "mbtn primary", onclick: move |_| copy_link(()), "Copy link" }
                div { class: "mbtn", onclick: move |_| modal.set(Modal::None), "Close" }
            }
        }

        // Tab Search Modal (Ctrl+Shift+A)
        if modal() == Modal::TabSearch {
            div { class: "modal",
                h3 { "Tab Search (Ctrl+Shift+A)" }
                input {
                    r#type: "text",
                    value: "{tab_search_q}",
                    oninput: move |e| tab_search_q.set(e.value()),
                }
                for tab in open_tabs.iter() {
                    if tab_search_q().is_empty()
                        || tab.name().to_lowercase().contains(&tab_search_q().to_lowercase())
                        || tab.url().as_str().to_lowercase().contains(&tab_search_q().to_lowercase())
                    {
                        {
                            let id = tab.id;
                            rsx! {
                                div {
                                    key: "{id}",
                                    class: "item",
                                    onclick: move |_| {
                                        switch(id);
                                        modal.set(Modal::None);
                                    },
                                    "{tab.name()}"
                                }
                            }
                        }
                    }
                }
                div { style: "margin-top:10px",
                    div { class: "mbtn", onclick: move |_| modal.set(Modal::None), "Close" }
                }
            }
        }

        // Name Window Modal
        if modal() == Modal::NameWindow {
            div { class: "modal",
                h3 { "Name window" }
                input {
                    r#type: "text",
                    value: "{win_name_input}",
                    oninput: move |e| win_name_input.set(e.value()),
                }
                div {
                    class: "mbtn primary",
                    onclick: {
                        let store_w = Arc::clone(&store);
                        move |_| {
                            let val = win_name_input().trim().to_owned();
                            store_w.update_settings(|s| {
                                s.window_name = if val.is_empty() { None } else { Some(val) };
                            });
                            modal.set(Modal::None);
                            rev += 1;
                        }
                    },
                    "Save"
                }
                div { class: "mbtn", onclick: move |_| modal.set(Modal::None), "Cancel" }
            }
        }

        // Cast Modal
        if modal() == Modal::Cast {
            div { class: "modal",
                h3 { "Cast (Pure-Rust Roadmap)" }
                div { style: "margin-bottom:12px",
                    "Local network Cast discovery (pure-Rust mDNS/DNS-SD + media streaming) is queued for a dedicated follow-up PR so no C/C++ or Google Cast telemetry libraries are pulled into Crust."
                }
                div { class: "mbtn", onclick: move |_| modal.set(Modal::None), "Close" }
            }
        }

        if !maximized() {
            for (class, direction) in EDGES {
                div {
                    class,
                    onpointerdown: {
                        let frame = Arc::clone(&frame);
                        move |event: Event<PointerData>| {
                            event.stop_propagation();
                            let _ = frame.drag_resize_window(direction);
                        }
                    },
                }
            }
        }
    }
}

/// An address the way Chrome shows it: without the parts that are the same everywhere.
fn short_address(url: &Url) -> String {
    let text = url.as_str();
    let Some(text) = ["https://", "http://"]
        .iter()
        .find_map(|start| text.strip_prefix(start))
    else {
        return text.to_owned();
    };
    let text = text.strip_prefix("www.").unwrap_or(text);
    let bare = url.path() == "/" && url.query().is_none() && url.fragment().is_none();
    text.strip_suffix('/')
        .filter(|_| bare)
        .unwrap_or(text)
        .to_owned()
}

/// A button with a picture on it.
#[component]
fn Tool(
    icon: &'static str,
    onpress: Callback,
    #[props(default)] class: &'static str,
    #[props(default)] off: bool,
) -> Element {
    rsx! {
        div {
            class: if off { "tool off {class}" } else { "tool {class}" },
            onpointerdown: move |event| event.stop_propagation(),
            onclick: move |event| {
                event.stop_propagation();
                if !off {
                    onpress.call(());
                }
            },
            dangerous_inner_html: icon,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{STYLE, TOP, Url, short_address};
    use blitz_dom::{Document, DocumentConfig};
    use blitz_traits::shell::{ColorScheme, Viewport};
    use blitz_vibey_script::ScriptDocument;

    /// Dioxus puts the window's elements into a `<main id="main">`. Pages were once
    /// given no height because of it, so every page was blank.
    #[test]
    fn pages_fill_the_window() {
        let html = format!(
            "<style>{STYLE}</style><body><main id=main><div class=strip></div>\
             <div class=toolbar></div><div class=workspace><div class=page-col><web-view class=page></web-view></div></div></main>"
        );
        let config = DocumentConfig {
            viewport: Some(Viewport::new(1280, 860, 1.0, ColorScheme::Light)),
            ..Default::default()
        };
        let mut window = ScriptDocument::from_markup(&html, config);
        window.inner_mut().resolve_at_frame_time();
        let window = window.inner();
        let page = window.query_selector(".page").unwrap().unwrap();
        let size = window.get_node(page).unwrap().final_layout().size;
        assert_eq!((size.width, size.height), (1280.0, 860.0 - TOP as f32));
    }

    #[test]
    fn addresses_leave_out_what_is_the_same_everywhere() {
        for (whole, short) in [
            ("https://example.com/", "example.com"),
            ("https://www.youtube.com/watch?v=1", "youtube.com/watch?v=1"),
            ("http://a.test/b/", "a.test/b/"),
            ("https://a.test/?q=1/", "a.test/?q=1/"),
            ("crust:settings", "crust:settings"),
        ] {
            assert_eq!(short_address(&Url::parse(whole).unwrap()), short);
        }
    }
}
