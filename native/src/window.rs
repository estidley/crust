//! Crust's window: tabs, toolbar, favorites bar, extensions pop-out, local profile switcher,
//! 3-dot Chrome-parity menu, keyboard shortcuts, and pages.

use crate::address::{
    self, BOOKMARKS, DOWNLOADS, EXTENSIONS, HISTORY, NEW_TAB, SETTINGS, TASK_MANAGER,
};
use crate::app::Events;
use crate::canvas::letters::{self, Font};
use crate::downloads::{self, State};
use crate::favicon;
use crate::internal::LOGO;
use crate::net::Net;
use crate::page::{Menu, Order, Orders, Picker, Surroundings};
use crate::pane::{self, Edit, Remote};
use crate::place;
use crate::qr;
use crate::settings::{self, SearchSettings, StartupMode, Store};
use crate::shelf::{Entry, Shelves};
use crate::shields::{self, AdBlockLevel, CookieBlockLevel, Shields};
use crate::suggest::{self, Hint, Kind};
use crate::{First, Incognito};
use blitz_dom::FontContext;
use blitz_traits::navigation::NavigationTarget;
use blitz_traits::net::{Request, Url};
use blitz_traits::shell::{ColorScheme, ShellProvider, Viewport};
use dioxus_native::prelude::dioxus_html::input_data::MouseButton;
use dioxus_native::prelude::*;
use dioxus_native::winit::event::{
    ButtonSource, MouseButton as SideButton, MouseScrollDelta, WindowEvent,
};
use dioxus_native::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use dioxus_native::winit::monitor::Fullscreen;
use dioxus_native::winit::window::ResizeDirection;
use dioxus_native::{NodeHandle, SubDocumentAttr, use_window};
use reqwest::header::{CACHE_CONTROL, HeaderValue};
use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;

const STYLE: &str = include_str!("window.css");
/// The height of the tabs and the toolbar together, as in `window.css`.
pub const TOP: f64 = 87.0;
/// The height of the bookmarks bar, when it's on. The sizes after it are in `window.css` too.
const BOOKMARKS_BAR: f64 = 33.0;
const BAR_EDGES: f64 = 16.0;
/// A bookmark without its title.
const BOOKMARK: f64 = 38.0;
const BOOKMARK_GAP: f64 = 2.0;
/// With this, a bookmark gets as wide as Chrome's: 150 pixels.
const TITLE_ON_BAR: f64 = 112.0;
const TITLE_IN_LIST: f64 = 226.0;
const MORE_BUTTON: f64 = 28.0;
/// The menu of a bookmark.
const BOOKMARK_MENU: (f64, f64) = (208.0, 128.0);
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

/// Chrome's arrows after the last bookmark that fits.
const MORE_BOOKMARKS: &str = concat!(
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\">",
    "<path d=\"M6 7l5 5-5 5M13 7l5 5-5 5\" fill=\"none\" stroke=\"currentColor\" ",
    "stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
    "</svg>"
);

/// To the place before, when finding words.
const ARROW_UP: &str = concat!(
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\">",
    "<path d=\"M6 15l6-6 6 6\" fill=\"none\" stroke=\"currentColor\" ",
    "stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
    "</svg>"
);

/// To the next place.
const ARROW_DOWN: &str = concat!(
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\">",
    "<path d=\"M6 9l6 6 6-6\" fill=\"none\" stroke=\"currentColor\" ",
    "stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
    "</svg>"
);

/// How long it says how to leave fullscreen.
const NOTE: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popout {
    None,
    Menu,
    Extensions,
    Profile,
    Shields,
    /// The bookmarks that don't fit on their bar.
    MoreBookmarks,
    /// What a right click on a bookmark offers.
    Bookmark,
    Downloads,
    /// What a right click on a page offers.
    Page,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modal {
    None,
    Qr,
    TabSearch,
    NameWindow,
    RenameBookmark,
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
    /// The load that brought what it shows now.
    shown: u64,
    remote: Option<Remote>,
    /// Where it was before it went on, in case that turns out to be a file to save.
    before: Option<(Vec<Url>, usize)>,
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
        cmd.arg("--beside");
        // Another window belongs to the same person.
        cmd.args(std::env::args().filter(|arg| arg.starts_with("--user-data-dir=")));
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
    // What the address bar offers for that, and which of it somebody chose with the arrow keys.
    let mut hints = use_signal(Vec::<Hint>::new);
    let mut hinted = use_signal(|| 0_usize);
    // Whether the address field got the focus just now, so that a click selects all of it.
    let mut fresh = use_signal(|| false);
    let mut bar = use_signal(|| None::<NodeHandle>);
    let mut popout = use_signal(|| Popout::None);
    let mut modal = use_signal(|| Modal::None);
    let mut maximized = use_signal(|| false);
    let mut fullscreen = use_signal(|| false);
    // The tab whose page has the whole window, and whether it says how to leave.
    let mut full_page = use_signal(|| None::<u64>);
    let mut note = use_signal(|| false);
    let mut zoom = use_signal({
        let z = store.settings().appearance.default_zoom;
        move || {
            pane::set_zoom(z);
            z
        }
    });
    let mut tab_search_q = use_signal(String::new);
    let mut win_name_input = use_signal({
        let n = store.settings().window_name.unwrap_or_default();
        move || n
    });
    let mut right_clicked = use_signal(|| None::<Menu>);
    // The tab with the bar for finding words, those words, and which of how many places it shows.
    let mut finding = use_signal(|| None::<(u64, String)>);
    let mut found = use_signal(|| (0_usize, 0_usize));
    let mut find_field = use_signal(|| None::<NodeHandle>);
    let find = use_callback(move |step: isize| {
        let Some((id, words)) = finding.peek().clone() else {
            return;
        };
        let tabs = tabs.peek();
        let remote = tabs.iter().find(|tab| tab.id == id);
        if let Some(remote) = remote.and_then(|tab| tab.remote.as_ref()) {
            remote.find(words, step);
        }
    });
    let stop_finding = use_callback(move |()| {
        if let Some((_, words)) = finding.write().as_mut() {
            words.clear();
        }
        find(0);
        finding.set(None);
        found.set((0, 0));
    });
    let start_finding = use_callback(move |()| {
        let now = *active.peek();
        let is_open = finding.peek().as_ref().is_some_and(|(id, _)| *id == now);
        if !is_open {
            stop_finding(());
            finding.set(Some((now, String::new())));
        } else if let Some(field) = find_field() {
            drop(field.set_focus(true));
            field
                .doc_mut()
                .with_text_input(field.node_id(), |mut text| text.select_all());
        }
    });
    // The bookmark whose menu is open, and where that menu goes.
    let mut chosen = use_signal(|| None::<(Entry, f64, f64)>);
    let mut bookmark_name = use_signal(String::new);
    let mut width = use_signal({
        let frame = Arc::clone(&frame);
        move || f64::from(frame.surface_size().width) / frame.scale_factor()
    });
    let titles = use_hook(|| Rc::new(RefCell::new(Titles::new(fonts.clone()))));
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

    // Bookmarks keep their icon, so that it's there before the page is.
    let keep_icon = {
        let (net, shelves) = (Arc::clone(&net), Arc::clone(&shelves));
        use_callback(move |(page, bookmark, icon): (Url, String, Option<Url>)| {
            if !shelves.is_bookmarked(&bookmark) {
                return;
            }
            // Where browsers look when a page doesn't name one.
            let usual = || page.join("/favicon.ico").ok();
            let Some(icon) = icon.or_else(usual).filter(|icon| may_show(icon, &page)) else {
                return;
            };
            let (net, shelves) = (Arc::clone(&net), Arc::clone(&shelves));
            spawn(async move {
                let icon = favicon::load(&net, icon, page).await;
                if icon.is_some_and(|icon| shelves.set_bookmark_icon(&bookmark, &icon)) {
                    rev += 1;
                }
            });
        })
    };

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
            let extra = if bar { BOOKMARKS_BAR } else { 0.0 };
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
            let asked = request.url.clone();
            spawn(async move {
                let loaded = pane::load(request, from, around).await;
                let mut tabs = tabs.write();
                let tab = tabs.iter_mut().find(|tab| tab.id == id);
                let Some(tab) = tab.filter(|tab| tab.turn == turn) else {
                    return;
                };
                let before = tab.before.take();
                if loaded.saving {
                    tab.loading = false;
                    popout.set(Popout::Downloads);
                    if tab.document.is_some() {
                        if let Some((visits, at)) = before {
                            (tab.visits, tab.at) = (visits, at);
                        }
                        return;
                    }
                }
                tab.shown = turn;
                loaded.remote.set_memory_saver(store.memory_saver());
                tab.remote = Some(loaded.remote);
                let at = tab.at;
                tab.icon = loaded.icon.filter(|icon| may_show(icon, &loaded.url));
                tab.visits[at] = loaded.url;
                tab.loading = false;
                tab.title = loaded.title;
                tab.document = Some(loaded.document);
                if loaded.worked {
                    let page = tab.url();
                    keep_icon((page.clone(), page.to_string(), tab.icon.clone()));
                    if *page != asked {
                        keep_icon((page.clone(), asked.to_string(), tab.icon.clone()));
                    }
                }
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

    let has_selection = use_callback(move |()| {
        let mut any = false;
        if let Some(bar) = bar() {
            bar.doc_mut().with_text_input(bar.node_id(), |text| {
                any = text
                    .editor()
                    .selected_text()
                    .is_some_and(|text| !text.is_empty());
            });
        }
        any
    });

    let select_bar = use_callback(move |()| {
        if let Some(bar) = bar() {
            bar.doc_mut()
                .with_text_input(bar.node_id(), |mut text| text.select_all());
        }
    });

    // Selected once the whole address is in the field.
    use_effect(move || {
        if fresh() {
            select_bar(());
        }
    });

    // The new tab stays behind the open one.
    let add_tab = use_callback(move |(request, from): (Request, Option<Url>)| {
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
            shown: 0,
            remote: None,
            before: None,
        };
        let end = tabs.peek().len();
        let place = place.filter(|_| from.is_some()).map_or(end, |at| at + 1);
        tabs.write().insert(place, tab);
        load((id, request, from));
        id
    });

    let new_tab = use_callback(move |(request, from): (Request, Option<Url>)| {
        let blank = request.url.as_str() == NEW_TAB;
        active.set(add_tab((request, from)));
        typed.set(None);
        if blank {
            focus_bar(());
        }
    });

    let go = use_callback(move |(id, request, from): (u64, Request, Option<Url>)| {
        if let Some(tab) = tabs.write().iter_mut().find(|tab| tab.id == id) {
            tab.before = Some((tab.visits.clone(), tab.at));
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
        let mut request = Request::get(url);
        if by == 0 {
            // The page itself may have changed, however long it said it wouldn't.
            let ask = HeaderValue::from_static("max-age=0");
            request.headers.insert(CACHE_CONTROL, ask);
        }
        load((id, request, None));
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
            let hint = hints.take().into_iter().nth(*hinted.peek());
            if let Some(hint) = hint.filter(|_| *hinted.peek() > 0) {
                typed.set(None);
                go((active(), Request::get(hint.url), None));
            } else if let Some(text) = typed.take().filter(|text| !text.trim().is_empty()) {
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
                let url = tab.url();
                shelves.toggle_bookmark(url.as_str(), &tab.title);
                keep_icon((url.clone(), url.to_string(), tab.icon.clone()));
                rev += 1;
            }
        })
    };

    let open_bookmark = use_callback(move |(url, behind): (String, bool)| {
        popout.set(Popout::None);
        let Ok(url) = Url::parse(&url) else { return };
        if behind {
            add_tab((Request::get(url), None));
        } else {
            go((active(), Request::get(url), None));
        }
    });

    let bookmark_menu = {
        let frame = Arc::clone(&frame);
        use_callback(move |(entry, x, y): (Entry, f64, f64)| {
            let (size, scale) = (frame.surface_size(), frame.scale_factor());
            let right = f64::from(size.width) / scale - BOOKMARK_MENU.0;
            let bottom = f64::from(size.height) / scale - BOOKMARK_MENU.1;
            chosen.set(Some((entry, x.min(right).max(0.0), y.min(bottom).max(0.0))));
            popout.set(Popout::Bookmark);
        })
    };

    let rename_bookmark = {
        let shelves = Arc::clone(&shelves);
        use_callback(move |()| {
            modal.set(Modal::None);
            if let Some((entry, ..)) = chosen() {
                shelves.rename_bookmark(&entry.url, bookmark_name().trim());
                rev += 1;
            }
        })
    };

    let toggle_popout = use_callback(move |which: Popout| {
        let open = popout() == which;
        popout.set(if open { Popout::None } else { which });
        modal.set(Modal::None);
    });

    let set_fullscreen = {
        let frame = Arc::clone(&frame);
        use_callback(move |(next, page): (bool, Option<u64>)| {
            // The page that had the window until now has to know.
            if let Some(old) = full_page.replace(page.filter(|_| next))
                && page != Some(old)
            {
                let tabs = tabs.peek();
                let tab = tabs.iter().find(|tab| tab.id == old);
                if let Some(remote) = tab.and_then(|tab| tab.remote.as_ref()) {
                    remote.leave_fullscreen();
                }
            }
            if fullscreen.replace(next) != next {
                frame.set_fullscreen(next.then_some(Fullscreen::Borderless(None)));
            }
            popout.set(Popout::None);
            note.set(next);
            if next {
                spawn(async move {
                    tokio::time::sleep(NOTE).await;
                    note.set(false);
                });
            }
        })
    };
    let toggle_fullscreen = use_callback(move |()| {
        let next = !*fullscreen.peek();
        set_fullscreen((next, None));
    });

    let frame_zoom = Arc::clone(&frame);
    let adjust_zoom = use_callback(move |delta: i16| {
        let cur = *zoom.peek() as i16;
        let next = if delta == 0 {
            100
        } else {
            (cur + delta).clamp(50, 200) as u16
        };
        zoom.set(next);
        pane::set_zoom(next);
        frame_zoom.request_redraw();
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

    // What the menu shows in gray. Its shortcuts answer too, instead of doing nothing.
    let not_yet = use_callback(move |what: &'static str| {
        popout.set(Popout::None);
        toast.set(Some(format!("Crust can't {what} yet.")));
    });

    let save_page = {
        let net = Arc::clone(&net);
        use_callback(move |()| {
            let tabs = tabs.peek();
            let tab = tabs.iter().find(|tab| tab.id == *active.peek());
            let url = tab.map(|tab| tab.url().clone());
            if let Some(url) = url.filter(|url| matches!(url.scheme(), "http" | "https")) {
                net.save_file(url.clone(), url, None, true);
                popout.set(Popout::Downloads);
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

    let clear_browsing_data = {
        let net = Arc::clone(&net);
        let shelves = Arc::clone(&shelves);
        let store = Arc::clone(&store);
        use_callback(move |()| {
            popout.set(Popout::None);
            shelves.forget_visits();
            net.forget_sites();
            store.update_settings(|s| {
                s.downloads_log.clear();
                s.startup.last_session_urls.clear();
            });
            toast.set(Some(
                "Deleted browsing history, cookies and what sites saved.".to_owned(),
            ));
            rev += 1;
        })
    };

    // Initial startup tabs honoring On Startup settings
    {
        let store = Arc::clone(&store);
        use_hook(move || {
            let First(first) = consume_context::<First>();
            if !first.is_empty() {
                for url in first {
                    new_tab((Request::get(url), None));
                }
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
                let mut usual_zoom = *zoom.peek();
                while let Some((id, order)) = inbox.recv().await {
                    match order {
                        Order::Open {
                            from,
                            options,
                            replace,
                            behind,
                        } => {
                            let beside = options.target == NavigationTarget::Blank;
                            let request = options.into_request();
                            if address::is_for_a_program(&request.url) {
                                settings::open_with_its_program(&request.url);
                                continue;
                            }
                            if !address::may_open(&from, &request.url) {
                                continue;
                            }
                            if beside && behind {
                                add_tab((request, Some(from)));
                            } else if beside {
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
                            let Some(tab) = tab.filter(|tab| tab.shown == turn && !tab.loading)
                            else {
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
                            if let Some(tab) = tab.filter(|tab| tab.shown == turn && !tab.loading) {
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
                        Order::Fullscreen(on) => {
                            if id == *active.peek() {
                                set_fullscreen((on, Some(id)));
                            }
                        }
                        Order::Found { now, all } => {
                            if id == *active.peek() {
                                found.set((now, all));
                            }
                        }
                        Order::Menu(menu) => {
                            if id == *active.peek() {
                                right_clicked.set(Some(*menu));
                                popout.set(Popout::Page);
                            }
                        }
                        Order::RefreshChrome => {
                            let settings = store_ref.settings();
                            for remote in tabs.peek().iter().filter_map(|tab| tab.remote.as_ref()) {
                                remote.set_memory_saver(settings.performance.memory_saver);
                            }
                            let new = settings.appearance.default_zoom;
                            if std::mem::replace(&mut usual_zoom, new) != new {
                                zoom.set(new);
                                pane::set_zoom(new);
                            }
                            rev += 1;
                        }
                    }
                }
            });
        });
    }

    // Global Chrome-parity keyboard shortcuts
    {
        let net_keys = Arc::clone(&net);
        let (shell, events, picker_esc, frame) = (
            Arc::clone(&shell),
            use_context::<Events>(),
            Arc::clone(&picker),
            Arc::clone(&frame),
        );
        let mut held = ModifiersState::empty();
        use_hook(move || {
            events.listen(move |event| match event {
                WindowEvent::Moved(_) => place::note(&*frame),
                // The side buttons of a mouse.
                WindowEvent::PointerButton { state, button, .. } if state.is_pressed() => {
                    match button {
                        ButtonSource::Mouse(SideButton::Back) => step(-1),
                        ButtonSource::Mouse(SideButton::Forward) => step(1),
                        _ => {}
                    }
                }
                WindowEvent::MouseWheel { delta, .. } if held.control_key() => {
                    let up = match delta {
                        MouseScrollDelta::LineDelta(_, y) => f64::from(*y),
                        MouseScrollDelta::PixelDelta(by) => by.y,
                        _ => 0.0,
                    };
                    if up != 0.0 {
                        adjust_zoom(if up > 0.0 { 10 } else { -10 });
                    }
                }
                WindowEvent::SurfaceResized(size) => {
                    place::note(&*frame);
                    let now = shell.is_window_maximized();
                    if now != *maximized.peek() {
                        maximized.set(now);
                    }
                    let now = f64::from(size.width) / frame.scale_factor();
                    if now != *width.peek() {
                        width.set(now);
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
                    // Ctrl+1 to Ctrl+8 are the first tabs, and Ctrl+9 is always the last.
                    let digits = [
                        KeyCode::Digit1,
                        KeyCode::Digit2,
                        KeyCode::Digit3,
                        KeyCode::Digit4,
                        KeyCode::Digit5,
                        KeyCode::Digit6,
                        KeyCode::Digit7,
                        KeyCode::Digit8,
                    ];
                    let nth = |at: Option<usize>| {
                        let tabs = tabs.peek();
                        let tab = at.map_or(tabs.last(), |at| tabs.get(at));
                        tab.map(|tab| tab.id)
                    };
                    match (held.control_key(), held.alt_key(), held.shift_key(), key) {
                        (true, false, false, digit) if digits.contains(&digit) => {
                            let at = digits.iter().position(|other| *other == digit);
                            if let Some(id) = nth(at) {
                                switch(id);
                            }
                        }
                        (true, false, false, KeyCode::Digit9) => {
                            if let Some(id) = nth(None) {
                                switch(id);
                            }
                        }
                        (true, false, false, KeyCode::KeyT) => open_own(NEW_TAB),
                        (true, false, true, KeyCode::KeyT) => reopen(()),
                        (true, false, false, KeyCode::KeyN) => spawn_crust_window(false),
                        (true, false, true, KeyCode::KeyN) => spawn_crust_window(true),
                        (true, false, false, KeyCode::KeyW | KeyCode::F4) => close(active()),
                        (true, false, false, KeyCode::Tab | KeyCode::PageDown) => {
                            switch(beside(1));
                        }
                        (true, false, true, KeyCode::Tab)
                        | (true, false, false, KeyCode::PageUp) => switch(beside(-1)),
                        (true, false, false, KeyCode::KeyL | KeyCode::KeyK | KeyCode::KeyE)
                        | (false, true, false, KeyCode::KeyD)
                        | (false, false, false, KeyCode::F6) => focus_bar(()),
                        (false, true, false, KeyCode::Home) => {
                            go((active(), Request::get(address::own(NEW_TAB)), None));
                        }
                        (true, false, false, KeyCode::KeyD) => star(()),
                        (true, false, false, KeyCode::KeyH) => open_own(HISTORY),
                        (true, false, false, KeyCode::KeyJ) => open_own(DOWNLOADS),
                        (true, false, true, KeyCode::Delete) => clear_browsing_data(()),
                        (true, false, true, KeyCode::KeyB) => toggle_bookmarks_bar(()),
                        (true, false, false, KeyCode::KeyP) => not_yet("print"),
                        (true, false, false, KeyCode::KeyF) => start_finding(()),
                        (true, false, false, KeyCode::KeyG)
                        | (false, false, false, KeyCode::F3) => find(1),
                        (true, false, true, KeyCode::KeyG) | (false, false, true, KeyCode::F3) => {
                            find(-1)
                        }
                        (true, false, false, KeyCode::KeyS) => save_page(()),
                        (true, false, true, KeyCode::KeyA) => modal.set(Modal::TabSearch),
                        (false, true, true, KeyCode::KeyR) => not_yet("show pages in reading mode"),
                        (false, true, true, KeyCode::KeyS) => toggle_popout(Popout::Shields),
                        (false, false, true, KeyCode::Escape) => open_own(TASK_MANAGER),
                        (true, false, true, KeyCode::KeyI)
                        | (false, false, false, KeyCode::F12) => {
                            not_yet("show developer tools");
                        }
                        (false, false, false, KeyCode::F11) => toggle_fullscreen(()),
                        (true, false, _, KeyCode::Equal)
                        | (true, false, false, KeyCode::NumpadAdd) => adjust_zoom(10),
                        (true, false, false, KeyCode::Minus | KeyCode::NumpadSubtract) => {
                            adjust_zoom(-10);
                        }
                        (true, false, false, KeyCode::Digit0 | KeyCode::Numpad0) => adjust_zoom(0),
                        (true, false, _, KeyCode::KeyR) | (_, false, _, KeyCode::F5) => {
                            // With Ctrl+F5 or Shift, everything on the page is asked for again.
                            if held.shift_key() || key == KeyCode::F5 && held.control_key() {
                                let tabs = tabs.peek();
                                let tab = tabs.iter().find(|tab| tab.id == *active.peek());
                                if let Some(tab) = tab {
                                    net_keys.cache.load_anew(tab.url());
                                }
                            }
                            step(0);
                        }
                        (false, true, false, KeyCode::ArrowLeft) => step(-1),
                        (false, true, false, KeyCode::ArrowRight) => step(1),
                        (false, false, false, KeyCode::Escape) => {
                            popout.set(Popout::None);
                            modal.set(Modal::None);
                            stop_finding(());
                            if full_page.peek().is_some() {
                                set_fullscreen((false, None));
                            }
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
    let (hint_shelves, hint_store) = (Arc::clone(&shelves), Arc::clone(&store));
    let (frame_menu, shell_menu, net_menu) =
        (Arc::clone(&frame), Arc::clone(&shell), Arc::clone(&net));
    let downloads = net.downloads.all();
    let is_saving = downloads.iter().any(|one| one.state == State::Running);
    let downloads_look = if is_saving { "opener busy" } else { "opener" };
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
        "tool opener shields-btn shields-down"
    } else {
        "tool opener shields-btn"
    };
    let bookmarks = shelves.bookmarks();
    let fitting = {
        let mut titles = titles.borrow_mut();
        let widths = bookmarks.iter().map(|entry| {
            let (_, title) = titles.cut(entry.name(), TITLE_ON_BAR);
            BOOKMARK + title + BOOKMARK_GAP
        });
        how_many_fit(widths, width() - BAR_EDGES)
    };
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
        if note() {
            div { class: "note",
                if full_page().is_some() { "Press Esc to leave fullscreen" } else { "Press F11 to leave fullscreen" }
            }
        }

        // Tab strip (horizontal tabs when vertical_tabs is off; window title/controls always here)
        // Like in Chrome, the page has all of the screen in fullscreen.
        div { class: "strip", class: if fullscreen() { "gone" }, onpointerdown: move |_| press_strip(()),
            Tool {
                icon: icon!("tab-list"),
                class: "opener tab-search-btn",
                early: true,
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
        div { class: "toolbar", class: if fullscreen() { "gone" },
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
                    onfocus: move |_| {
                        // The whole address, so that copying it copies all of it.
                        let tabs = tabs.peek();
                        let tab = tabs.iter().find(|tab| tab.id == *active.peek());
                        let whole = tab.map(|tab| tab.url().as_str());
                        let whole = whole.filter(|url| *url != NEW_TAB).unwrap_or_default();
                        typed.set(Some(whole.to_owned()));
                        fresh.set(true);
                    },
                    onclick: move |_| {
                        if fresh.replace(false) && !has_selection(()) {
                            select_bar(());
                        }
                    },
                    onblur: move |_| {
                        typed.set(None);
                        hints.set(Vec::new());
                        fresh.set(false);
                    },
                    oninput: move |event| {
                        let text = event.value();
                        hints.set(suggest::hints(&text, &hint_shelves, &hint_store.settings().search));
                        hinted.set(0);
                        typed.set(Some(text));
                        fresh.set(false);
                    },
                    onkeydown: move |event| match event.key() {
                        Key::Named(NamedKey::Enter) => {
                            event.prevent_default();
                            submit(());
                        }
                        Key::Named(NamedKey::Escape) => {
                            typed.set(None);
                            hints.set(Vec::new());
                        }
                        Key::Named(key @ (NamedKey::ArrowDown | NamedKey::ArrowUp)) => {
                            let count = hints.peek().len();
                            if count > 0 {
                                event.prevent_default();
                                let by = if key == NamedKey::ArrowDown { 1 } else { count - 1 };
                                let next = (*hinted.peek() + by) % count;
                                hinted.set(next);
                            }
                        }
                        _ => {}
                    },
                }
                Tool { icon: icon!("bookmark"), class: star_class, onpress: star }
                if !hints().is_empty() {
                    div { class: "hints",
                        for (at, hint) in hints().into_iter().enumerate() {
                            div {
                                class: if at == hinted() { "hint-row now" } else { "hint-row" },
                                // The field loses the focus before a click is complete.
                                onpointerdown: move |event| {
                                    event.stop_propagation();
                                    event.prevent_default();
                                    if event.trigger_button() == Some(MouseButton::Primary) {
                                        hinted.set(at.max(1));
                                        if at == 0 {
                                            hints.set(Vec::new());
                                        }
                                        submit(());
                                    }
                                },
                                span {
                                    class: "menu-ic",
                                    dangerous_inner_html: match hint.kind {
                                        Kind::Search => icon!("search"),
                                        Kind::Page => icon!("history"),
                                        Kind::Bookmark => icon!("bookmark"),
                                    },
                                }
                                span { class: "hint-text", "{hint.text}" }
                                if !hint.note.is_empty() {
                                    span { class: "hint-note", "{hint.note}" }
                                }
                            }
                        }
                    }
                }
            }
            // Crust Shields (official brand toast icon) with live blocked-count badge
            div {
                class: "{shields_btn_class}",
                onpointerdown: move |event| {
                    event.stop_propagation();
                    if event.trigger_button() == Some(MouseButton::Primary) {
                        toggle_popout(Popout::Shields);
                    }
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
                class: "opener",
                early: true,
                onpress: move |()| toggle_popout(Popout::Extensions),
            }
            // Like Chrome's, it's there once something was downloaded.
            if !downloads.is_empty() {
                Tool {
                    icon: icon!("downloads"),
                    class: downloads_look,
                    early: true,
                    onpress: move |()| toggle_popout(Popout::Downloads),
                }
            }
            // Local Profile avatar button (uses pack `profile.svg` in Incognito)
            div {
                class: if incognito { "tool opener" } else { "tool opener avatar-btn" },
                onpointerdown: move |event| {
                    event.stop_propagation();
                    if event.trigger_button() == Some(MouseButton::Primary) {
                        toggle_popout(Popout::Profile);
                    }
                },
                dangerous_inner_html: if incognito { icon!("profile") } else { settings::avatar_svg(&cur_profile.avatar_id) },
            }
            // Chrome-style 3-dot Menu button (vertical dots, not the pack's horizontal hamburger)
            Tool {
                icon: MENU_THREE_DOTS,
                class: "opener",
                early: true,
                onpress: move |()| toggle_popout(Popout::Menu),
            }
        }

        // Bookmarks bar
        if cur_settings.appearance.show_bookmarks_bar {
            div { class: "favbar", class: if fullscreen() { "gone" },
                if bookmarks.is_empty() {
                    span { class: "hint", "For quick access, place your bookmarks here on the bookmarks bar." }
                }
                for entry in bookmarks.iter().take(fitting) {
                    Bookmark {
                        key: "{entry.url}",
                        entry: entry.clone(),
                        title: titles.borrow_mut().cut(entry.name(), TITLE_ON_BAR).0,
                        icon: shelves.bookmark_icon(&entry.url),
                        class: "bookmark",
                        onopen: open_bookmark,
                        onmenu: bookmark_menu,
                    }
                }
                if fitting < bookmarks.len() {
                    Tool {
                        icon: MORE_BOOKMARKS,
                        class: "opener more",
                        early: true,
                        onpress: move |()| toggle_popout(Popout::MoreBookmarks),
                    }
                }
            }
        }

        // Action toast banner
        if let Some(msg) = toast() {
            div { class: "toast",
                span { "{msg}" }
                div { class: "mbtn", onclick: move |_| toast.set(None), "Dismiss" }
            }
        }

        if let Some((_, words)) = finding().filter(|(id, _)| *id == active()) {
            div { class: "menu findbar",
                input {
                    r#type: "text",
                    value: words.clone(),
                    onmounted: move |event: Event<MountedData>| {
                        let field = event.downcast::<NodeHandle>().cloned();
                        find_field.set(field.clone());
                        spawn(async move {
                            if let Some(field) = field {
                                drop(field.set_focus(true));
                            }
                        });
                    },
                    oninput: move |event| {
                        if let Some((_, words)) = finding.write().as_mut() {
                            *words = event.value();
                        }
                        find(0);
                    },
                    onkeydown: move |event| {
                        if event.key() == Key::Named(NamedKey::Enter) {
                            event.prevent_default();
                            find(if event.modifiers().shift() { -1 } else { 1 });
                        }
                    },
                }
                span { class: "count",
                    if !words.is_empty() {
                        "{(found().0 + 1).min(found().1)}/{found().1}"
                    }
                }
                div { class: "vline" }
                Tool { icon: ARROW_UP, class: "small", off: found().1 == 0, onpress: move |()| find(-1) }
                Tool { icon: ARROW_DOWN, class: "small", off: found().1 == 0, onpress: move |()| find(1) }
                Tool { icon: icon!("close-tab"), class: "small", onpress: move |()| stop_finding(()) }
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

        // Bookmarks that don't fit on their bar
        if popout() == Popout::MoreBookmarks {
            div { class: "menu pop-more",
                for entry in bookmarks.iter().skip(fitting) {
                    Bookmark {
                        key: "{entry.url}",
                        entry: entry.clone(),
                        title: titles.borrow_mut().cut(entry.name(), TITLE_IN_LIST).0,
                        icon: shelves.bookmark_icon(&entry.url),
                        class: "item bookmark",
                        onopen: open_bookmark,
                        onmenu: bookmark_menu,
                    }
                }
            }
        }

        // Right-click menu of a bookmark
        if popout() == Popout::Bookmark {
            if let Some((entry, left, top)) = chosen() {
                {
                    let (opened, deleted) = (entry.url.clone(), entry.url.clone());
                    let shelves = Arc::clone(&shelves);
                    rsx! {
                        div { class: "menu pop-bookmark", style: "left:{left}px;top:{top}px",
                            div { class: "item", onclick: move |_| open_bookmark((opened.clone(), true)), "Open in new tab" }
                            div { class: "line" }
                            div {
                                class: "item",
                                onclick: move |_| {
                                    popout.set(Popout::None);
                                    bookmark_name.set(entry.name().to_owned());
                                    modal.set(Modal::RenameBookmark);
                                },
                                "Rename…"
                            }
                            div {
                                class: "item",
                                onclick: move |_| {
                                    popout.set(Popout::None);
                                    shelves.remove_bookmark(&deleted);
                                    rev += 1;
                                },
                                "Delete"
                            }
                        }
                    }
                }
            }
        }

        if popout() == Popout::Page {
            if let Some(menu) = right_clicked() {
                PageMenu {
                    parts: menu_parts(&menu, can_go_back, can_go_forward, &cur_settings.search),
                    left: f64::from(menu.at.0),
                    top: f64::from(menu.at.1) + TOP + if cur_settings.appearance.show_bookmarks_bar { BOOKMARKS_BAR } else { 0.0 },
                    room: (width(), f64::from(frame_menu.surface_size().height) / frame_menu.scale_factor()),
                    onchoose: move |what: Choice| {
                        popout.set(Popout::None);
                        let remote = {
                            let tabs = tabs.peek();
                            let tab = tabs.iter().find(|tab| tab.id == *active.peek());
                            tab.and_then(|tab| tab.remote.clone())
                        };
                        match what {
                            Choice::Step(by) => step(by),
                            Choice::OpenBeside(url) => {
                                add_tab((Request::get(url), Some(menu.page.clone())));
                            }
                            Choice::Search(url) => new_tab((Request::get(url), None)),
                            Choice::Put(text) => {
                                let _ = shell_menu.set_clipboard_text(text);
                            }
                            Choice::Save(url) => {
                                net_menu.save_file(url, menu.page.clone(), None, true);
                                popout.set(Popout::Downloads);
                            }
                            Choice::Edit(edit) => {
                                if let Some(remote) = remote {
                                    remote.edit(edit);
                                }
                            }
                        }
                    },
                }
            }
        }

        if popout() == Popout::Downloads {
            div { class: "menu pop-dl",
                div { class: "subhead", "Downloads" }
                for one in downloads.iter().rev().take(8).cloned() {
                    DownloadRow {
                        key: "{one.id}",
                        name: one.name(),
                        news: one.news(),
                        progress: one.progress().filter(|_| one.state == State::Running),
                        running: one.state == State::Running,
                        onshow: {
                            let path = one.path.clone();
                            move |()| {
                                popout.set(Popout::None);
                                downloads::show(&path);
                            }
                        },
                        onstop: {
                            let net = Arc::clone(&net);
                            move |()| {
                                net.downloads.stop(one.id);
                                rev += 1;
                            }
                        },
                    }
                }
                div { class: "line" }
                div { class: "item", onclick: move |_| open_own(DOWNLOADS), "Show all downloads" }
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
                div { class: "item off", "Print…" span { "Not yet" } }
                div {
                    class: "item",
                    onclick: move |_| {
                        popout.set(Popout::None);
                        start_finding(());
                    },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("search") } "Find…" }
                    span { "Ctrl+F" }
                }
                div { class: "subhead", "Cast, save, and share" }
                div {
                    class: "item",
                    onclick: move |_| save_page(()),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("downloads") } "Save page as…" }
                    span { "Ctrl+S" }
                }
                div { class: "item", onclick: move |_| copy_link(()),
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("share") } "Copy link" }
                }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); modal.set(Modal::Qr); },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("share") } "Create QR code" }
                }
                div { class: "item off", "Cast…" span { "Not yet" } }
                div { class: "line" }
                div { class: "subhead", "More tools" }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); modal.set(Modal::TabSearch); },
                    div { class: "item-l", span { class: "menu-ic", dangerous_inner_html: icon!("tabs") } "Tab search" }
                    span { "Ctrl+Shift+A" }
                }
                div { class: "item", onclick: move |_| { popout.set(Popout::None); modal.set(Modal::NameWindow); }, "Name window…" }
                div { class: "item", onclick: move |_| toggle_vertical_tabs(()), if vert_tabs { "Show tabs horizontally" } else { "Show tabs vertically" } }
                div { class: "item", onclick: move |_| open_own("crust:settings#profiles"), "Customize Crust" }
                div { class: "item off", "Reading mode" span { "Not yet" } }
                div { class: "item", onclick: move |_| open_own("crust:settings#performance"), "Performance" }
                div { class: "item", onclick: move |_| open_own(TASK_MANAGER), "Task manager" span { "Shift+Esc" } }
                div { class: "item off", "Developer tools" span { "Not yet" } }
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

        // Rename Bookmark Modal
        if modal() == Modal::RenameBookmark {
            div { class: "modal",
                h3 { "Rename bookmark" }
                input {
                    r#type: "text",
                    value: "{bookmark_name}",
                    onmounted: move |event: Event<MountedData>| {
                        let input = event.downcast::<NodeHandle>().cloned();
                        spawn(async move {
                            if let Some(input) = input {
                                drop(input.set_focus(true));
                            }
                        });
                    },
                    oninput: move |event| bookmark_name.set(event.value()),
                    onkeydown: move |event| {
                        if event.key() == Key::Named(NamedKey::Enter) {
                            rename_bookmark(());
                        }
                    },
                }
                div { class: "mbtn primary", onclick: move |_| rename_bookmark(()), "Save" }
                div { class: "mbtn", onclick: move |_| modal.set(Modal::None), "Cancel" }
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

/// The window can read any file, so a page from the web mustn't name one as its icon.
fn may_show(icon: &Url, page: &Url) -> bool {
    match icon.scheme() {
        "data" | "http" | "https" => true,
        "file" => page.scheme() == "file",
        _ => false,
    }
}

/// How many bookmarks fit on their bar. If some don't, there's a button for them.
fn how_many_fit(widths: impl IntoIterator<Item = f64>, room: f64) -> usize {
    let (mut end, mut beside_button) = (0.0, 0);
    let mut all = 0;
    for width in widths {
        end += width;
        if end > room {
            return beside_button;
        }
        all += 1;
        if end <= room - MORE_BUTTON {
            beside_button = all;
        }
    }
    all
}

/// Cuts a title that is too wide. Also returns how wide it is then.
fn shorten(title: &str, room: f64, mut measure: impl FnMut(&str) -> f64) -> (String, f64) {
    let whole = measure(title);
    if whole <= room {
        return (title.to_owned(), whole);
    }
    let ends: Vec<_> = title.char_indices().map(|(end, _)| end).collect();
    let cut = |end: usize| format!("{}…", title[..end].trim_end());
    let fitting = ends.partition_point(|&end| measure(&cut(end)) <= room);
    let short = cut(fitting.checked_sub(1).map_or(0, |last| ends[last]));
    let width = measure(&short);
    (short, width)
}

/// The titles of bookmarks, cut to the room they have. Blitz can't draw the dots of
/// `text-overflow` yet, and the bar has to know how wide they are anyway.
struct Titles {
    fonts: FontContext,
    known: HashMap<(String, u32), (String, f64)>,
}

impl Titles {
    fn new(fonts: FontContext) -> Self {
        let known = HashMap::new();
        Self { fonts, known }
    }

    fn cut(&mut self, title: &str, room: f64) -> (String, f64) {
        let key = (title.to_owned(), room as u32);
        if let Some(known) = self.known.get(&key) {
            return known.clone();
        }
        let font = Rc::new(Font {
            families: "\"Segoe UI\", sans-serif".to_owned(),
            size: 12.0,
            ..Font::default()
        });
        let fonts = &mut self.fonts;
        let cut = shorten(title, room, |text| letters::line(fonts, &font, text).width);
        self.known.insert(key, cut.clone());
        cut
    }
}

/// A bookmark, on the bar or in the list of those that don't fit on it.
#[component]
fn Bookmark(
    entry: Entry,
    title: String,
    icon: Option<String>,
    class: &'static str,
    /// The address, and whether it opens in a tab behind this one.
    onopen: Callback<(String, bool)>,
    onmenu: Callback<(Entry, f64, f64)>,
) -> Element {
    let (here, behind) = (entry.url.clone(), entry.url.clone());
    rsx! {
        div {
            class,
            onclick: move |event| onopen.call((here.clone(), event.modifiers().ctrl())),
            onauxclick: move |event| {
                if event.trigger_button() == Some(MouseButton::Auxiliary) {
                    onopen.call((behind.clone(), true));
                }
            },
            oncontextmenu: move |event| {
                let place = event.client_coordinates();
                onmenu.call((entry.clone(), place.x, place.y));
            },
            if let Some(icon) = icon {
                img { class: "favicon", src: "{icon}" }
            } else {
                span { class: "favicon", dangerous_inner_html: icon!("globe") }
            }
            span { class: "name", "{title}" }
        }
    }
}

/// What somebody can choose after a right click.
#[derive(Clone, PartialEq)]
enum Choice {
    Step(isize),
    OpenBeside(Url),
    Search(Url),
    /// Puts a text on the clipboard.
    Put(String),
    Save(Url),
    Edit(Edit),
}

/// Lines of the menu for a right click, with the shortcut and what they do. Lines that do nothing
/// now are gray, and nothing at all is a line between groups.
type Part = Option<(String, &'static str, Option<Choice>)>;

fn menu_parts(menu: &Menu, back: bool, forward: bool, search: &SearchSettings) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut add = |text: &str, keys, what| parts.push(Some((text.to_owned(), keys, what)));
    let web = |url: &Url| matches!(url.scheme(), "http" | "https");
    if let Some(link) = &menu.link {
        let open = address::may_open(&menu.page, link).then(|| Choice::OpenBeside(link.clone()));
        add("Open link in new tab", "", open);
        add(
            "Save link as…",
            "",
            web(link).then(|| Choice::Save(link.clone())),
        );
        add("Copy link address", "", Some(Choice::Put(link.to_string())));
    }
    if let Some(image) = &menu.image {
        let open = address::may_open(&menu.page, image).then(|| Choice::OpenBeside(image.clone()));
        add("Open image in new tab", "", open);
        let data = image.scheme() == "data";
        add(
            "Save image as…",
            "",
            (web(image) || data).then(|| Choice::Save(image.clone())),
        );
        add(
            "Copy image address",
            "",
            Some(Choice::Put(image.to_string())),
        );
    }
    let edit = |what, can: bool| can.then_some(Choice::Edit(what));
    let has_text = menu.text.is_some();
    if menu.editable {
        add("Cut", "Ctrl+X", edit(Edit::Cut, has_text));
        add("Copy", "Ctrl+C", edit(Edit::Copy, has_text));
        add("Paste", "Ctrl+V", edit(Edit::Paste, true));
        add("Select all", "Ctrl+A", edit(Edit::SelectAll, true));
    } else if let Some(text) = &menu.text {
        add("Copy", "Ctrl+C", edit(Edit::Copy, true));
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut short: String = text.chars().take(24).collect();
        if short.len() < text.len() {
            short.push('…');
        }
        let found = Url::parse(&search.search_url_for(&text)).ok();
        add(
            &format!("Search the web for “{short}”"),
            "",
            found.map(Choice::Search),
        );
    }
    if parts.is_empty() {
        let mut add = |text: &str, keys, what| parts.push(Some((text.to_owned(), keys, what)));
        add("Back", "Alt+Left", back.then_some(Choice::Step(-1)));
        add("Forward", "Alt+Right", forward.then_some(Choice::Step(1)));
        add("Reload", "Ctrl+R", Some(Choice::Step(0)));
        parts.push(None);
        let page = web(&menu.page).then(|| Choice::Save(menu.page.clone()));
        parts.push(Some(("Save page as…".to_owned(), "", page)));
        let address = Choice::Put(menu.page.to_string());
        parts.push(Some(("Copy page address".to_owned(), "", Some(address))));
    }
    parts
}

#[component]
fn PageMenu(
    parts: Vec<Part>,
    left: f64,
    top: f64,
    room: (f64, f64),
    onchoose: Callback<Choice>,
) -> Element {
    // As tall as `window.css` makes it.
    let tall = parts
        .iter()
        .map(|part| if part.is_some() { 32.0 } else { 11.0 });
    let tall = tall.sum::<f64>() + 14.0;
    let left = left.min(room.0 - 288.0).max(0.0);
    let top = if top + tall > room.1 {
        (top - tall).max(0.0)
    } else {
        top
    };
    rsx! {
        div { class: "menu pop-page", style: "left:{left}px;top:{top}px",
            for part in parts {
                if let Some((text, keys, what)) = part {
                    div {
                        class: if what.is_some() { "item" } else { "item off" },
                        onclick: move |_| {
                            if let Some(what) = &what {
                                onchoose.call(what.clone());
                            }
                        },
                        "{text}"
                        span { "{keys}" }
                    }
                } else {
                    div { class: "line" }
                }
            }
        }
    }
}

/// A file in the list of downloads.
#[component]
fn DownloadRow(
    name: String,
    news: String,
    progress: Option<u64>,
    running: bool,
    onshow: Callback,
    onstop: Callback,
) -> Element {
    rsx! {
        div { class: "dl",
            div { class: "dl-top",
                span { class: "name", "{name}" }
                if running {
                    div { class: "mbtn", onclick: move |_| onstop.call(()), "Cancel" }
                } else {
                    div { class: "mbtn", onclick: move |_| onshow.call(()), "Show" }
                }
            }
            if let Some(progress) = progress {
                div { class: "dl-bar", div { class: "dl-done", style: "width:{progress}%" } }
            }
            div { class: "dl-news", "{news}" }
        }
    }
}

/// A button with a picture on it.
#[component]
fn Tool(
    icon: &'static str,
    onpress: Callback,
    #[props(default)] class: &'static str,
    #[props(default)] off: bool,
    /// It acts when it's pressed, not when it's let go. Chrome's menus open like that.
    #[props(default)]
    early: bool,
) -> Element {
    rsx! {
        div {
            class: if off { "tool off {class}" } else { "tool {class}" },
            onpointerdown: move |event| {
                event.stop_propagation();
                if early && !off && event.trigger_button() == Some(MouseButton::Primary) {
                    onpress.call(());
                }
            },
            onclick: move |event| {
                event.stop_propagation();
                if !early && !off {
                    onpress.call(());
                }
            },
            dangerous_inner_html: icon,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BOOKMARK, BOOKMARKS_BAR, STYLE, TOP, Url, how_many_fit, may_show, short_address, shorten,
    };
    use blitz_dom::{Document, DocumentConfig};
    use blitz_traits::shell::{ColorScheme, Viewport};
    use blitz_vibey_script::ScriptDocument;

    /// Lays out the window with something between the toolbar and the page. Dioxus puts its
    /// elements into a `<main id="main">`.
    fn laid_out(between: &str) -> ScriptDocument {
        let html = format!(
            "<style>{STYLE}</style><body><main id=main><div class=strip></div>\
             <div class=toolbar></div>{between}<div class=workspace><div class=page-col><web-view class=page></web-view></div></div></main>"
        );
        let config = DocumentConfig {
            viewport: Some(Viewport::new(1280, 860, 1.0, ColorScheme::Light)),
            ..Default::default()
        };
        let mut window = ScriptDocument::from_markup(&html, config);
        window.inner_mut().resolve_at_frame_time();
        window
    }

    fn size(window: &ScriptDocument, part: &str) -> (f32, f32) {
        let window = window.inner();
        let part = window.query_selector(part).unwrap().unwrap();
        let size = window.get_node(part).unwrap().final_layout().size;
        (size.width, size.height)
    }

    /// Pages were once given no height because of the `<main>`, so every page was blank.
    #[test]
    fn pages_fill_the_window() {
        let window = laid_out("");
        assert_eq!(size(&window, ".page"), (1280.0, 860.0 - TOP as f32));
    }

    #[test]
    fn bookmarks_have_the_sizes_that_are_counted_on() {
        let window = laid_out(
            "<div class=favbar><div class=bookmark><span class=favicon></span>\
             <span class=name></span></div></div>",
        );
        let page = 860.0 - (TOP + BOOKMARKS_BAR) as f32;
        assert_eq!(size(&window, ".page"), (1280.0, page));
        assert_eq!(size(&window, ".bookmark"), (BOOKMARK as f32, 26.0));
        assert_eq!(size(&window, ".favicon"), (16.0, 16.0));
    }

    #[test]
    fn bookmarks_leave_room_for_the_button_after_them() {
        for (room, fitting) in [(400.0, 4), (399.0, 3), (320.0, 2), (0.0, 0)] {
            assert_eq!(how_many_fit([100.0; 4], room), fitting);
        }
    }

    #[test]
    fn long_titles_end_in_dots() {
        let measure = |text: &str| 10.0 * text.chars().count() as f64;
        for (title, short, width) in [
            ("abcd", "abcd", 40.0),
            ("abcdef", "abc…", 40.0),
            ("ab cdef", "ab…", 30.0),
            ("äöüäöü", "äöü…", 40.0),
        ] {
            assert_eq!(shorten(title, 40.0, measure), (short.to_owned(), width));
        }
    }

    #[test]
    fn pages_cant_show_files_as_their_icon() {
        let url = |text| Url::parse(text).unwrap();
        let (web, local) = (url("https://a.test/"), url("file:///C:/a.html"));
        assert!(may_show(&url("https://b.test/icon.png"), &web));
        assert!(may_show(&url("data:image/png;base64,AAAA"), &web));
        assert!(!may_show(&url("file:///C:/icon.png"), &web));
        assert!(may_show(&url("file:///C:/icon.png"), &local));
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
