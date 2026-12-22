//! Opens the window at once and gets the graphics ready behind it. Starting
//! those takes most of the time that Crust needs to start.

use crate::dialogs;
use crate::window::TOP;
use anyrender::{RegisterResourceError, RenderContext, ResourceId, WindowHandle, WindowRenderer};
use anyrender_vello::{VelloRendererOptions, VelloScenePainter, VelloWindowRenderer};
use blitz_shell::{BlitzApplication, BlitzShellEvent, BlitzShellProxy, View, WindowConfig};
use blitz_vibey_script::set_frame_interval;
use dioxus_native::DioxusDocument;
use dioxus_native::prelude::{ScopeId, provide_context};
use dioxus_native::winit::application::ApplicationHandler;
use dioxus_native::winit::event::{StartCause, WindowEvent};
use dioxus_native::winit::event_loop::ActiveEventLoop;
use dioxus_native::winit::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    Win32WindowHandle, WindowHandle as Handle,
};
use dioxus_native::winit::window::{Window, WindowId};
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC,
};

/// How long the window may wait for the graphics before it looks at new events.
const PATIENCE: Duration = Duration::from_millis(4);

/// The colors of the tab strip and the toolbar in `window.css`, as Windows
/// writes them: blue, green, red.
const STRIP: u32 = 0x191c26;
const TOOLBAR: u32 = 0x242b43;
const STRIP_HEIGHT: f64 = 42.0;

type Place = (Frame, u32, u32);

/// The window, for drawing in it from another thread. It only hands out its
/// handle on its own thread, so this one was asked for there.
struct Frame {
    handle: Win32WindowHandle,
    /// Keeps the window open for as long as something draws in it.
    _window: Arc<dyn WindowHandle>,
}

// SAFETY: Windows lets any thread draw in a window, and the handle is only a
// number. The window itself is never used here.
unsafe impl Send for Frame {}
// SAFETY: as above.
unsafe impl Sync for Frame {}

impl Frame {
    fn new(window: Arc<dyn WindowHandle>) -> Option<Self> {
        let handle = window.window_handle().ok()?.as_raw();
        let RawWindowHandle::Win32(handle) = handle else {
            return None;
        };
        let _window = window;
        Some(Self { handle, _window })
    }
}

impl HasWindowHandle for Frame {
    fn window_handle(&self) -> Result<Handle<'_>, HandleError> {
        // SAFETY: the window stays open for as long as this exists.
        Ok(unsafe { Handle::borrow_raw(RawWindowHandle::Win32(self.handle)) })
    }
}

impl HasDisplayHandle for Frame {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

/// Draws the window, as soon as it can.
pub struct Painter {
    place: Option<Sender<Place>>,
    coming: Receiver<VelloWindowRenderer>,
    ready: Option<VelloWindowRenderer>,
}

impl Painter {
    /// Starts getting ready. The window can come later.
    pub fn new() -> Self {
        let (place, places) = channel::<Place>();
        let (sender, coming) = channel();
        thread::spawn(move || {
            let mut painter = VelloWindowRenderer::with_options(VelloRendererOptions::default());
            // This fails if Crust closes before it opened, and then nothing is lost.
            if let Ok((window, width, height)) = places.recv() {
                painter.resume(Arc::new(window), width, height, || {});
                let _ = sender.send(painter);
            }
        });
        Self {
            place: Some(place),
            coming,
            ready: None,
        }
    }
}

impl RenderContext for Painter {
    fn try_register_custom_resource(
        &mut self,
        resource: Box<dyn Any>,
    ) -> Result<ResourceId, RegisterResourceError> {
        let ready = self.ready.as_mut();
        ready
            .expect("only a drawn window has resources")
            .try_register_custom_resource(resource)
    }

    fn unregister_resource(&mut self, id: ResourceId) {
        if let Some(ready) = &mut self.ready {
            ready.unregister_resource(id);
        }
    }
}

impl WindowRenderer for Painter {
    type ScenePainter<'a> = VelloScenePainter<'a, 'a>;

    fn resume<F: FnOnce() + 'static>(
        &mut self,
        window: Arc<dyn WindowHandle>,
        width: u32,
        height: u32,
        _: F,
    ) {
        if let Some(place) = self.place.take() {
            let frame = Frame::new(window).expect("Windows gives every window a handle");
            // If the thread is gone, `complete_resume` says so.
            let _ = place.send((frame, width, height));
        }
    }

    fn complete_resume(&mut self) -> bool {
        if self.ready.is_none() {
            match self.coming.recv_timeout(PATIENCE) {
                Ok(painter) => self.ready = Some(painter),
                Err(RecvTimeoutError::Timeout) => return false,
                Err(RecvTimeoutError::Disconnected) => panic!("the graphics can't start"),
            }
        }
        self.ready
            .as_mut()
            .is_some_and(VelloWindowRenderer::complete_resume)
    }

    fn suspend(&mut self) {
        if let Some(ready) = &mut self.ready {
            ready.suspend();
        }
    }

    fn is_active(&self) -> bool {
        self.ready
            .as_ref()
            .is_some_and(VelloWindowRenderer::is_active)
    }

    fn is_pending(&self) -> bool {
        self.place.is_none() && !self.is_active()
    }

    fn set_size(&mut self, width: u32, height: u32) {
        if let Some(ready) = &mut self.ready {
            ready.set_size(width, height);
        }
    }

    fn render<F: FnOnce(&mut Self::ScenePainter<'_>)>(&mut self, draw: F) {
        if let Some(ready) = &mut self.ready {
            ready.render(draw);
        }
    }
}

type Listener = Box<dyn FnMut(&WindowEvent)>;

/// Lets the window's own code see events before pages do.
#[derive(Clone, Default)]
pub struct Events(Rc<RefCell<Option<Listener>>>);

impl Events {
    pub fn listen(&self, listener: impl FnMut(&WindowEvent) + 'static) {
        *self.0.borrow_mut() = Some(Box::new(listener));
    }
}

pub struct App {
    config: Option<WindowConfig<Painter>>,
    shell: BlitzApplication<Painter>,
    events: Events,
}

impl App {
    pub fn new(
        proxy: BlitzShellProxy,
        queue: Receiver<BlitzShellEvent>,
        config: WindowConfig<Painter>,
    ) -> Self {
        Self {
            config: Some(config),
            shell: BlitzApplication::new(proxy, queue),
            events: Events::default(),
        }
    }
}

impl ApplicationHandler for App {
    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        if let Some(config) = self.config.take() {
            let mut view = View::init(config, event_loop, &self.shell.proxy);
            paint_first(&*view.window);
            own_dialogs(&*view.window);
            keep_pace(&*view.window);
            let (id, window) = (view.window_id(), Arc::clone(&view.window));
            let events = self.events.clone();
            let document = view.downcast_doc_mut::<DioxusDocument>();
            let shell = document.inner.borrow().shell_provider.clone();
            document.vdom.in_scope(ScopeId::ROOT, || {
                provide_context(window);
                provide_context(shell);
                provide_context(events);
            });
            document.initial_build();
            view.request_redraw();
            self.shell.windows.insert(id, view);
        }
        self.shell.can_create_surfaces(event_loop);
    }

    fn resumed(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.shell.resumed(event_loop);
    }

    fn suspended(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.shell.suspended(event_loop);
    }

    fn destroy_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.shell.destroy_surfaces(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.shell.about_to_wait(event_loop);
    }

    fn new_events(&mut self, event_loop: &dyn ActiveEventLoop, cause: StartCause) {
        self.shell.new_events(event_loop, cause);
    }

    fn window_event(&mut self, event_loop: &dyn ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(listener) = self.events.0.borrow_mut().as_mut() {
            listener(&event);
        }
        if let WindowEvent::Moved(_) = event
            && let Some(view) = self.shell.windows.get(&id)
        {
            keep_pace(&*view.window);
        }
        self.shell.window_event(event_loop, id, event);
    }

    fn proxy_wake_up(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.shell.proxy_wake_up(event_loop);
    }
}

/// Dialogs that pages open belong to the window.
fn own_dialogs(window: &dyn Window) {
    if let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|handle| handle.as_raw())
    {
        dialogs::set_owner(handle.hwnd.get());
    }
}

/// Pages draw as often as the display that the window is on shows something new.
fn keep_pace(window: &dyn Window) {
    let mode = window
        .current_monitor()
        .and_then(|on| on.current_video_mode());
    if let Some(rate) = mode.and_then(|mode| mode.refresh_rate_millihertz()) {
        set_frame_interval(Duration::from_secs_f64(1000.0 / f64::from(rate.get())));
    }
}

/// Fills the window with Crust's colors, so it looks like itself while the
/// graphics start.
fn paint_first(window: &dyn Window) {
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|handle| handle.as_raw())
    else {
        return;
    };
    let (size, scale) = (window.surface_size(), window.scale_factor());
    let line = |at: f64| (at * scale).round() as i32;
    let (right, bottom) = (size.width as i32, size.height as i32);
    let parts = [
        (STRIP, 0, line(STRIP_HEIGHT)),
        (TOOLBAR, line(STRIP_HEIGHT), line(TOP)),
        (STRIP, line(TOP), bottom),
    ];
    let window = handle.hwnd.get() as _;
    // SAFETY: the window exists while this runs, and everything made here is
    // also given back here.
    unsafe {
        let canvas = GetDC(window);
        for (color, top, bottom) in parts {
            let brush = CreateSolidBrush(color);
            let area = RECT {
                left: 0,
                top,
                right,
                bottom,
            };
            FillRect(canvas, &area, brush);
            DeleteObject(brush);
        }
        ReleaseDC(window, canvas);
    }
}
