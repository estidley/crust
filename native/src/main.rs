//! Crust, a web browser in which every part is Rust, the page engine included.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod address;
mod ahead;
mod app;
mod asks;
mod bridge;
mod bytes;
mod cache;
mod canvas;
mod cookies;
mod crypto;
mod database;
mod dialogs;
mod downloads;
mod favicon;
mod internal;
mod media;
mod memory;
mod net;
mod os;
mod page;
mod pane;
mod place;
mod qr;
mod scroll;
mod settings;
mod shelf;
mod shields;
mod storage;
mod suggest;
mod tools;
mod wasm;
mod window;
mod worker;

use crate::downloads::Downloads;
use app::{App, Painter};
use blitz_dom::{BULLET_FONT, DocumentConfig, FontContext, StyleThreading};
use blitz_html::HtmlProvider;
use blitz_shell::{BlitzShellProxy, WindowConfig, create_default_event_loop};
use blitz_traits::net::{NetProvider, Url};
use dioxus_native::prelude::VirtualDom;
use dioxus_native::winit::icon::Icon;
use dioxus_native::winit::platform::windows::{WinIcon, WindowAttributesWindows};
use dioxus_native::winit::window::Theme;
use dioxus_native::{DioxusDocument, LogicalSize, WindowAttributes};
use linebender_resource_handle::Blob;
use net::{Net, Parts};
use settings::Store;
use shelf::Shelves;
use shields::Shields;
use std::path::PathBuf;
use std::sync::Arc;
use std::{env, fs};
use tokio::runtime::Runtime;

#[global_allocator]
static MEMORY: memory::Memory = memory::Memory;

/// The number `build.rs` gives the icon inside the program.
const ICON: u16 = 1;

/// Trying every kind of graphics makes Crust start later and use more memory.
/// This picks one, such as `vulkan`, `dx12` or `gl`.
const GRAPHICS: &str = "WGPU_BACKEND";

/// The page to open first, if one was given.
#[derive(Clone)]
pub struct First(Vec<Url>);

/// Whether this window was launched in Incognito mode.
#[derive(Clone, Copy)]
pub struct Incognito(pub bool);

#[cfg(target_os = "windows")]
fn harden_dll_search_order() {
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetDllDirectoryW(path_name: *const u16) -> i32;
        fn SetDefaultDllDirectories(directory_flags: u32) -> i32;
    }
    let empty = [0u16];
    unsafe {
        let _ = SetDllDirectoryW(empty.as_ptr());
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    }
}

#[cfg(not(target_os = "windows"))]
fn harden_dll_search_order() {}

fn main() {
    harden_dll_search_order();
    if env::var_os(GRAPHICS).is_none() && has_vulkan() {
        // SAFETY: nothing else runs yet that could read it at the same time.
        unsafe { env::set_var(GRAPHICS, "vulkan") };
    }
    let painter = Painter::new();
    tools::give_to_pages();
    rustls_graviola::default_provider()
        .install_default()
        .expect("nothing else picks the encryption");
    let runtime = Runtime::new().expect("Windows can start threads");
    let _inside = runtime.enter();

    let options = || env::args().take_while(|arg| arg != "--");
    let incognito = options().any(|arg| arg == "--incognito");
    let folder = profile();
    if let Some(folder) = &folder {
        // Without it Crust still works, it just forgets.
        let _ = fs::create_dir_all(folder);
    }
    let store = Arc::new(Store::open(folder.as_deref()));
    let search = store.settings().search;
    os::register_if_installed();
    let first = pages(env::args().skip(1));
    let first = First(first.map(|text| address::given(&text, &search)).collect());

    let events = create_default_event_loop();
    let (proxy, queue) = BlitzShellProxy::new(events.create_proxy());
    let lists = folder.as_ref().map(|folder| folder.join("Filter Lists"));
    let shields = Arc::new(Shields::open(folder.as_deref(), lists.as_deref()));
    let net = Net::new(
        runtime.handle().clone(),
        Arc::new(proxy.clone()),
        Arc::clone(&shields),
        Arc::new(Downloads::new(Arc::clone(&store), !incognito)),
        folder.as_deref().filter(|_| !incognito),
    );
    let kept = Arc::clone(&net);
    for url in &first.0 {
        // The window takes longer to open than most pages take to arrive.
        net.visit_early(url);
    }
    let parts: Arc<dyn NetProvider> = Arc::new(Parts::new(Arc::clone(&net), None, None));
    let mut fonts = FontContext::default();
    let bullets = Blob::new(Arc::new(BULLET_FONT) as _);
    fonts.collection.register_fonts(bullets, None);

    let shelf_dir = if incognito { None } else { folder.as_deref() };
    let window = VirtualDom::new(window::Window);
    window.provide_root_context(net);
    window.provide_root_context(shields);
    window.provide_root_context(Arc::new(Shelves::open(shelf_dir)));
    window.provide_root_context(store);
    window.provide_root_context(Incognito(incognito));
    window.provide_root_context(fonts.clone());
    window.provide_root_context(first);

    let document = DioxusDocument::new(
        window,
        DocumentConfig {
            net_provider: Some(parts),
            html_parser_provider: Some(Arc::new(HtmlProvider)),
            font_ctx: Some(fonts),
            style_threading: StyleThreading::Parallel,
            ..Default::default()
        },
    );
    let title = if incognito {
        "Crust (Incognito)"
    } else {
        "Crust"
    };
    let taskbar = WindowAttributesWindows::default().with_taskbar_icon(icon());
    let looks = WindowAttributes::default()
        .with_title(title)
        .with_window_icon(icon())
        .with_platform_attributes(Box::new(taskbar))
        .with_surface_size(LogicalSize::new(1280, 860))
        .with_min_surface_size(LogicalSize::new(480, 320))
        // In dark mode the engine makes pages dark, but leaves their text black.
        .with_theme(Some(Theme::Light))
        .with_decorations(false);
    let beside = options().any(|arg| arg == "--beside");
    let looks = place::restore(looks, folder.as_deref(), beside);
    let config = WindowConfig::with_attributes(Box::new(document), painter, looks);
    let app = App::new(proxy, queue, config);
    let end = events.run_app(Box::new(app));
    kept.save();
    if !incognito {
        place::save(folder.as_deref());
    }
    end.expect("the window can open");
}

/// What Crust was asked to open. After `--`, nothing is an option any more, so that links can't
/// pass for one.
fn pages(args: impl Iterator<Item = String>) -> impl Iterator<Item = String> {
    let mut only_pages = false;
    args.filter(move |arg| {
        let was = only_pages;
        only_pages |= arg == "--";
        was || !arg.starts_with("--")
    })
}

/// Graphics drivers bring Vulkan along, so almost every computer has it.
fn has_vulkan() -> bool {
    let windows = env::var_os("SystemRoot").map(PathBuf::from);
    windows.is_some_and(|windows| windows.join(r"System32\vulkan-1.dll").exists())
}

/// Where Crust saves things: `--user-data-dir` if given, otherwise the usual place.
fn profile() -> Option<PathBuf> {
    let mut options = env::args().take_while(|arg| arg != "--");
    let chosen = options.find_map(|arg| {
        arg.strip_prefix("--user-data-dir=")
            .map(|path| PathBuf::from(path.trim_matches('"')))
    });
    chosen
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join(r"Crust\Native")))
}

fn icon() -> Option<Icon> {
    WinIcon::from_resource(ICON, None).ok().map(Icon::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_cannot_pass_for_options() {
        let args = ["--incognito", "a", "--", "b", "--user-data-dir=c"];
        let pages: Vec<_> = pages(args.map(str::to_owned).into_iter()).collect();
        assert_eq!(pages, ["a", "b", "--user-data-dir=c"]);
    }
}
