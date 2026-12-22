//! Crust, a web browser in which every part is Rust, the page engine included.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod address;
mod app;
mod asks;
mod bridge;
mod canvas;
mod cookies;
mod crypto;
mod database;
mod dialogs;
mod favicon;
mod internal;
mod media;
mod memory;
mod net;
mod page;
mod pane;
mod qr;
mod settings;
mod shelf;
mod shields;
mod tools;
mod wasm;
mod window;
mod worker;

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
pub struct First(Option<Url>);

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

    let incognito = env::args().any(|arg| arg == "--incognito");
    let folder = profile();
    if let Some(folder) = &folder {
        // Without it Crust still works, it just forgets.
        let _ = fs::create_dir_all(folder);
    }
    let store = Arc::new(Store::open(folder.as_deref()));
    let search = store.settings().search;
    let first = env::args().skip(1).find(|arg| !arg.starts_with("--"));
    let first = First(first.map(|text| address::read_with_search(&text, &search)));

    let events = create_default_event_loop();
    let (proxy, queue) = BlitzShellProxy::new(events.create_proxy());
    let lists = folder.as_ref().map(|folder| folder.join("Filter Lists"));
    let shields = Arc::new(Shields::open(folder.as_deref(), lists.as_deref()));
    let net = Net::new(
        runtime.handle().clone(),
        Arc::new(proxy.clone()),
        Arc::clone(&shields),
    );
    if let First(Some(url)) = &first {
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
    let config = WindowConfig::with_attributes(Box::new(document), painter, looks);
    let app = App::new(proxy, queue, config);
    events.run_app(Box::new(app)).expect("the window can open");
}

/// Graphics drivers bring Vulkan along, so almost every computer has it.
fn has_vulkan() -> bool {
    let windows = env::var_os("SystemRoot").map(PathBuf::from);
    windows.is_some_and(|windows| windows.join(r"System32\vulkan-1.dll").exists())
}

/// Where Crust saves things: `--user-data-dir` if given, otherwise the usual place.
fn profile() -> Option<PathBuf> {
    let chosen = env::args().find_map(|arg| {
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
