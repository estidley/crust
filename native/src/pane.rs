//! Runs each page on a thread of its own, so that a busy page never holds up the window.
//!
//! The window has a [`PageView`] where the page is shown. It sends the page what the user does, and
//! shows the last picture that the page made of itself. Everything else about a page — its scripts,
//! styles and layout — stays on the page's thread, where it is made, used and dropped.

use crate::canvas;
use crate::media::Com;
use crate::page::{self, Facts, Loaded, Page, Picker, Start, Surroundings};
use crate::scroll::{BAR, Bar, Glide, Hold, Look, Picture, Place, Spot, Step};
use anyrender::Scene;
use blitz_dom::node::ScrollbarColor;
use blitz_dom::{
    BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, FontContext, WHEEL_LINE_PX,
};
use blitz_traits::events::{
    BlitzDataTransfer, BlitzDragDataStoreMode, BlitzDragOperation, BlitzKeyEvent,
    BlitzPointerEvent, DataTransferItemKind, KeyState, MouseEventButton, PointerCoords, UiEvent,
    UiEventData,
};
use blitz_traits::net::{Request, Url};
use blitz_traits::shell::{ClipboardError, ShellProvider, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::{ScriptStep, Slice};
use dioxus_native::SubDocumentAttr;
use dioxus_native::prelude::{Code, Key, Location, Modifiers};
use dioxus_native::winit::cursor::CursorIcon;
use kurbo::{Point, Vec2};
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

/// Only reserved, not used up. As much as the main thread has, see `build.rs`.
const STACK: usize = 256 << 20;
/// How long a page without anything to do sleeps at most. Pictures that left the screen are
/// forgotten after some time, which nothing else reminds it of.
const REST: Duration = Duration::from_secs(2);
/// How soon a page is painted again when something ran in it that doesn't seem to have changed it.
const UNSURE_PACE: Duration = Duration::from_millis(250);
/// Animations always get a frame this often, however long the page takes to paint.
const ANIMATION_PACE: Duration = Duration::from_micros(16_600);
/// How often an animation that nobody sees moves on, in case it comes into view.
const UNSEEN_PACE: Duration = Duration::from_millis(250);
/// How often a hidden page that changes works out its layout.
const HIDDEN_PACE: Duration = Duration::from_secs(1);
/// How long the picture of a hidden page is kept, for when somebody comes right back.
const KEPT: Duration = Duration::from_secs(20);
/// How long a new page may wait for its style sheets before it's shown without them.
const PATIENCE: Duration = Duration::from_secs(2);

/// How long scripts may run before the page handles input and is painted again. Pages that take long
/// to paint get longer, so that painting takes no more than a fifth of the time.
const SLICE: Duration = Duration::from_millis(16);
const LONGEST_SLICE: Duration = Duration::from_millis(250);
/// How long a page stays at the place its address names while things above it still load.
const LOADING: Duration = Duration::from_secs(5);
/// How long a page keeps its scrollbar at least when its content only fits with it.
const SETTLED: Duration = Duration::from_secs(1);

/// What the window tells a page.
enum ToPage {
    /// An event, when it happened, and the scroll step that the window has already shown for it.
    Input(UiEvent, Instant, Option<u64>),
    /// Someone uses the scrollbar.
    Scroll(Step, u64),
    /// The page has another size, scale or zoom now.
    View(Viewport),
    /// Whether anybody can see the page.
    Shown(bool),
    Edit(Edit),
    /// Find words, and go on by some places.
    Find(String, isize),
    LeaveFullscreen,
}

/// What the window's menus can do with a text on a page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// Lets the window's menus reach a page.
#[derive(Clone)]
pub struct Remote {
    line: Sender<ToPage>,
    shared: Arc<Shared>,
}

impl Remote {
    pub fn set_memory_saver(&self, enabled: bool) {
        if self.shared.memory_saver.swap(enabled, Ordering::SeqCst) != enabled {
            self.shared.wake();
        }
    }

    pub fn leave_fullscreen(&self) {
        let _ = self.line.send(ToPage::LeaveFullscreen);
        self.shared.wake();
    }

    pub fn find(&self, words: String, step: isize) {
        let _ = self.line.send(ToPage::Find(words, step));
        self.shared.wake();
    }

    pub fn edit(&self, what: Edit) {
        // This only fails when the page is gone.
        let _ = self.line.send(ToPage::Edit(what));
        self.shared.wake();
    }
}

/// What a page's thread and the window's both use.
pub struct Shared {
    window: Arc<dyn ShellProvider>,
    picture: Mutex<Arc<Picture>>,
    /// Someone clicked or typed, so scripts should make way.
    hurry: Arc<AtomicBool>,
    /// The window hasn't shown the last picture yet, so there is no use for another one.
    waiting: AtomicBool,
    /// Something changed since the last picture.
    dirty: AtomicBool,
    /// Nobody needs the page any more.
    over: AtomicBool,
    memory_saver: AtomicBool,
    /// Whether the pointer is over the page.
    hovered: AtomicBool,
    /// None hides the cursor.
    cursor: Mutex<Option<CursorIcon>>,
    /// What dropping something here would do.
    effect: Mutex<BlitzDragOperation>,
    waker: Mutex<Option<Waker>>,
    /// How the page is shown, for the one that takes its place if it crashes.
    view: Mutex<Option<Viewport>>,
}

/// Pages can panic. That mustn't take the window along.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn new(window: Arc<dyn ShellProvider>) -> Arc<Self> {
        Arc::new(Self {
            window,
            picture: Mutex::default(),
            hurry: Arc::default(),
            waiting: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
            over: AtomicBool::new(false),
            memory_saver: AtomicBool::new(false),
            hovered: AtomicBool::new(false),
            cursor: Mutex::new(Some(CursorIcon::Default)),
            effect: Mutex::default(),
            waker: Mutex::default(),
            view: Mutex::default(),
        })
    }

    fn wake(&self) {
        if let Some(waker) = lock(&self.waker).as_ref() {
            waker.wake_by_ref();
        }
    }

    fn show(&self, picture: Picture) {
        *lock(&self.picture) = Arc::new(picture);
        self.waiting.store(true, Ordering::SeqCst);
        self.window.request_redraw();
    }
}

/// What a page may do with the window: everything but running it.
pub struct PageShell(pub Arc<Shared>);

impl ShellProvider for PageShell {
    fn request_redraw(&self) {
        // Scripts change pages thousands of times in a row. The first time is enough.
        if !self.0.dirty.swap(true, Ordering::SeqCst) {
            self.0.wake();
        }
    }

    fn set_cursor(&self, icon: Option<CursorIcon>) {
        let changed = std::mem::replace(&mut *lock(&self.0.cursor), icon) != icon;
        if changed && self.0.hovered.load(Ordering::SeqCst) {
            self.0.window.set_cursor(icon);
        }
    }

    fn set_ime_enabled(&self, is_enabled: bool) {
        self.0.window.set_ime_enabled(is_enabled);
    }

    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        self.0.window.set_ime_cursor_area(x, y, width, height);
    }

    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        self.0.window.request_clipboard_text()
    }

    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.0.window.set_clipboard_text(text)
    }
}

/// How large pages are shown, in percent.
static ZOOM: AtomicU16 = AtomicU16::new(100);

pub fn set_zoom(percent: u16) {
    ZOOM.store(percent, Ordering::SeqCst);
}

/// Stands in the window's own document for a page on another thread.
struct PageView {
    /// Always empty. The window writes the page's size and scale into it.
    inner: BaseDocument,
    line: Sender<ToPage>,
    shared: Arc<Shared>,
    picker: Arc<Picker>,
    tab: u64,
    /// What the page heard last about where it is shown.
    sent: RefCell<Option<Viewport>>,
    shown: Cell<Option<bool>>,
    picking: bool,
    glide: RefCell<Glide>,
    /// Where the pointer is, in pixels of the screen.
    pointer: Cell<Option<Point>>,
    /// What the pointer does with the scrollbar.
    hold: Cell<Option<Hold>>,
}

impl PageView {
    fn new(
        line: Sender<ToPage>,
        shared: Arc<Shared>,
        picker: Arc<Picker>,
        tab: u64,
        fonts: FontContext,
    ) -> Self {
        let config = DocumentConfig {
            font_ctx: Some(fonts),
            ua_stylesheets: Vec::new(),
            ..Default::default()
        };
        Self {
            inner: BaseDocument::new(config),
            line,
            shared,
            picker,
            tab,
            sent: RefCell::default(),
            shown: Cell::new(None),
            picking: false,
            glide: RefCell::default(),
            pointer: Cell::new(None),
            hold: Cell::new(None),
        }
    }

    fn tell(&self, message: ToPage) {
        // This only fails when the page is gone, and then there's nobody to tell.
        let _ = self.line.send(message);
        self.shared.wake();
    }

    fn picture_now(&self) -> Arc<Picture> {
        let picture = Arc::clone(&lock(&self.shared.picture));
        self.glide.borrow_mut().heard(picture.heard);
        picture
    }

    /// Moves the picture at once, and says which step that was.
    fn go(&self, step: Step, place: &Place) -> u64 {
        let number = self.glide.borrow_mut().go(step, place, Instant::now());
        self.shared.window.request_redraw();
        number
    }

    fn scroll(&self, step: Step, place: &Place) {
        let number = self.go(step, place);
        self.tell(ToPage::Scroll(step, number));
    }

    fn bar(&self, picture: &Picture) -> Option<Bar> {
        picture.bar?;
        let view = self.inner.viewport();
        let (width, height) = view.window_size;
        let shown = self
            .glide
            .borrow_mut()
            .shown(&picture.place, Instant::now());
        Some(Bar::new(
            width.into(),
            height.into(),
            view.hidpi_scale.into(),
            &picture.place,
            shown,
        ))
    }

    /// Whether the wheel scrolls the page itself here.
    fn scrolls_page(&self, picture: &Picture, at: Point) -> bool {
        let shown = self
            .glide
            .borrow_mut()
            .shown(&picture.place, Instant::now());
        let moved = (picture.place.at - shown) * picture.place.scale;
        !picture.wheels.iter().any(|(place, still)| {
            let moved = if *still { 0.0 } else { moved };
            place.contains(at - Vec2::new(0.0, moved))
        })
    }

    /// Where that is, in pixels of the screen from the page's corner.
    fn on_screen(&self, at: &PointerCoords) -> Point {
        let scale = f64::from(self.inner.viewport().hidpi_scale);
        Point::new(
            f64::from(at.client_x) * scale,
            f64::from(at.client_y) * scale,
        )
    }

    /// Whether the scrollbar uses this event, so that the page doesn't hear of it.
    fn use_bar(&self, event: &UiEventData) -> bool {
        let point = |event: &BlitzPointerEvent| self.on_screen(&event.coords);
        match event {
            UiEventData::PointerMove(event) => {
                let at = point(event);
                let before = self.pointer.replace(Some(at));
                let picture = self.picture_now();
                let Some(bar) = self.bar(&picture) else {
                    self.hold.set(None);
                    return false;
                };
                let is_over = bar.contains(at);
                if is_over || before.is_some_and(|before| bar.contains(before)) {
                    self.shared.window.request_redraw();
                }
                if let Some(Hold::Thumb(below)) = self.hold.get() {
                    let to = bar.place_for(at.y - below, &picture.place);
                    self.scroll(Step::To(to), &picture.place);
                }
                self.hold.get().is_some() || (is_over && event.buttons.is_empty())
            }
            UiEventData::PointerDown(event) => {
                let at = point(event);
                self.pointer.set(Some(at));
                let picture = self.picture_now();
                let bar = self.bar(&picture).filter(|bar| bar.contains(at));
                let Some(bar) = bar else {
                    return false;
                };
                if event.button == MouseEventButton::Main {
                    let spot = bar.spot(at.y, &picture.place);
                    self.hold.set(Some(Hold::new(spot, Instant::now())));
                    if let Spot::Rest(step) = spot {
                        self.scroll(Step::By(step), &picture.place);
                    }
                    self.shared.window.request_redraw();
                }
                true
            }
            UiEventData::PointerUp(_) | UiEventData::PointerCancel(_) => {
                self.shared.window.request_redraw();
                self.hold.take().is_some()
            }
            UiEventData::PointerLeave(_) => {
                self.pointer.set(None);
                self.shared.window.request_redraw();
                false
            }
            _ => false,
        }
    }

    /// Tells the page if it is shown in another way than it knows.
    fn sync(&self) {
        let mut view = self.inner.viewport().clone();
        view.zoom *= f32::from(ZOOM.load(Ordering::SeqCst)) / 100.0;
        // Pages of other tabs have no size.
        let shown = view.window_size.0 > 0 && view.window_size.1 > 0;
        if shown && self.sent.borrow().as_ref() != Some(&view) {
            *self.sent.borrow_mut() = Some(view.clone());
            self.tell(ToPage::View(view));
        }
        if self.shown.replace(Some(shown)) != Some(shown) {
            self.tell(ToPage::Shown(shown));
        }
    }
}

impl Document for PageView {
    fn inner(&self) -> DocGuard<'_> {
        DocGuard::Ref(&self.inner)
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        DocGuardMut::Ref(&mut self.inner)
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        if let UiEventData::Wheel(wheel) = &event.data
            && wheel.mods.contains(Modifiers::CONTROL)
        {
            // Changes the zoom.
            return;
        }
        match &event.data {
            UiEventData::PointerMove(_) | UiEventData::PointerDown(_) | UiEventData::Wheel(_) => {
                self.shared.hovered.store(true, Ordering::SeqCst);
            }
            UiEventData::PointerLeave(_) => self.shared.hovered.store(false, Ordering::SeqCst),
            _ => {}
        }
        if self.use_bar(&event.data) {
            return;
        }
        let mut step = None;
        if let UiEventData::Wheel(wheel) = &event.data {
            let at = self.on_screen(&wheel.coords);
            let picture = self.picture_now();
            let (_, y) = wheel.delta.to_pixels(WHEEL_LINE_PX);
            if y != 0.0 && !wheel.mods.contains(Modifiers::SHIFT) && self.scrolls_page(&picture, at)
            {
                step = Some(self.go(Step::By(-y), &picture.place));
            }
        }
        let is_urgent = matches!(
            event.data,
            UiEventData::PointerDown(_) | UiEventData::PointerUp(_) | UiEventData::KeyDown(_)
        );
        if is_urgent {
            self.shared.hurry.store(true, Ordering::Relaxed);
        }
        let event = detach(event, &self.shared);
        self.tell(ToPage::Input(event, Instant::now(), step));
    }

    fn keeps_pointer(&self) -> bool {
        true
    }

    fn takes_keys(&self) -> bool {
        true
    }

    fn poll(&mut self, _: Option<Context>) -> bool {
        self.sync();
        let picking = self.picker.is_active(self.tab);
        if std::mem::replace(&mut self.picking, picking) != picking
            || self.picker.has_hides(self.tab)
        {
            self.shared.wake();
        }
        false
    }

    fn picture(&self) -> Option<Vec<(Arc<Scene>, (f64, f64))>> {
        self.sync();
        let picture = self.picture_now();
        if self.shared.waiting.swap(false, Ordering::SeqCst) {
            self.shared.wake();
        }
        if let Some(mut hold) = self.hold.get() {
            if let Some(step) = hold.repeat(Instant::now()) {
                self.scroll(Step::By(step), &picture.place);
            }
            self.hold.set(Some(hold));
            if matches!(hold, Hold::Rest { .. }) {
                self.shared.window.request_redraw();
            }
        }
        let shown = {
            let mut glide = self.glide.borrow_mut();
            let shown = glide.shown(&picture.place, Instant::now());
            if glide.is_moving() {
                self.shared.window.request_redraw();
            }
            shown
        };
        let moved = ((picture.place.at - shown) * picture.place.scale).round();
        let parts = picture.parts.iter().map(|(part, still)| {
            let moved = if *still { 0.0 } else { moved };
            (Arc::clone(part), (0.0, moved))
        });
        let mut parts: Vec<_> = parts.collect();
        if let (Some(bar), Some(look)) = (self.bar(&picture), &picture.bar) {
            let pointer = self.pointer.get().filter(|at| bar.contains(*at));
            let is_held = matches!(self.hold.get(), Some(Hold::Thumb(_)));
            let scene = bar.draw(look, pointer.map(|at| at.y), is_held);
            parts.push((Arc::new(scene), (0.0, 0.0)));
        }
        Some(parts)
    }

    fn cursor(&self) -> Option<Option<CursorIcon>> {
        let bar = self.bar(&self.picture_now());
        let on_bar = |bar: Bar| self.pointer.get().is_some_and(|at| bar.contains(at));
        if self.hold.get().is_some() || bar.is_some_and(on_bar) {
            return Some(Some(CursorIcon::Default));
        }
        Some(*lock(&self.shared.cursor))
    }
}

impl Drop for PageView {
    fn drop(&mut self) {
        self.shared.over.store(true, Ordering::SeqCst);
        self.shared.wake();
    }
}

/// Gives an event lists of its own. The window goes on changing its lists, and it's an error when
/// two threads use one at once.
fn detach(mut event: UiEvent, shared: &Shared) -> UiEvent {
    match &mut event.data {
        UiEventData::PointerMove(event)
        | UiEventData::PointerUp(event)
        | UiEventData::PointerDown(event)
        | UiEventData::PointerCancel(event)
        | UiEventData::PointerLeave(event) => {
            let others = event.active_pointers.borrow().clone();
            event.active_pointers = Arc::default();
            *event.active_pointers.borrow_mut() = others;
        }
        UiEventData::DragOver(event) => {
            let own = copy_of(&mut event.data_transfer_mut());
            // The window wants to know at once what dropping it here would do, so it gets what the
            // page said last.
            event
                .data_transfer_mut()
                .set_drop_effect(*lock(&shared.effect));
            event.data_transfer = Arc::default();
            *event.data_transfer_mut() = own;
        }
        UiEventData::DragLeave(event) | UiEventData::Drop(event) => {
            let own = copy_of(&mut event.data_transfer_mut());
            event.data_transfer = Arc::default();
            *event.data_transfer_mut() = own;
        }
        _ => {}
    }
    event
}

fn copy_of(drag: &mut BlitzDataTransfer) -> BlitzDataTransfer {
    let mode = drag.mode();
    let mut copy = BlitzDataTransfer::new();
    // Files can't be read in every mode.
    drag.set_mode(BlitzDragDataStoreMode::ReadWrite);
    copy.set_mode(BlitzDragDataStoreMode::ReadWrite);
    for item in drag.items() {
        if item.kind() == DataTransferItemKind::Text {
            match drag.data_unchecked(item.format()) {
                Some(data) => copy.set_data_unchecked(item.format(), data.to_owned()),
                None => copy.add_unfetched(item.format()),
            }
        }
    }
    for file in drag.files() {
        copy.add_file(Path::to_path_buf(file));
    }
    copy.set_effect_allowed_str(drag.effect_allowed_str());
    copy.set_drop_effect(drag.drop_effect());
    drag.set_mode(mode);
    copy.set_mode(mode);
    copy
}

struct Wakes(Thread);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visibility {
    Shown,
    /// Keep the scene and pixels for a quick switch back.
    Keeping(Instant),
    /// The scene is gone but the image cache is still warm.
    Hidden,
    /// Memory Saver released the pixels. Events still wake the page.
    Sleeping,
}

impl Visibility {
    fn shown(self) -> bool {
        self == Self::Shown
    }

    fn after_grace(self, now: Instant, saver: bool) -> Self {
        match self {
            Self::Shown => self,
            Self::Keeping(since) if now.duration_since(since) < KEPT => self,
            _ if saver => Self::Sleeping,
            _ => Self::Hidden,
        }
    }
}

/// Runs a page on its thread.
struct Runner {
    page: Page,
    ears: Rc<Receiver<ToPage>>,
    shared: Arc<Shared>,
    waker: Waker,
    view: Viewport,
    /// The page has another size, and its scripts don't know yet.
    resized: bool,
    visibility: Visibility,
    compact_video: bool,
    started: Instant,
    painted: bool,
    resolved: Instant,
    /// How often it had changed when it was painted.
    seen: u64,
    /// Something ran since then, but the page hasn't changed.
    is_unsure: bool,
    /// Only endless animations go on, and none of them could be seen in the last picture.
    moves_unseen: bool,
    /// The last scroll step of the window that the page has done.
    heard: u64,
    /// How long making the last picture took.
    cost: Duration,
    /// Where the page's address made it scroll to. Its place can move while the page loads.
    named: Option<f64>,
    /// Until when the page keeps its scrollbar, whatever its content does.
    keeps_bar: Option<Instant>,
}

impl Runner {
    /// Says whether there was anything to do.
    fn turn(&mut self) -> bool {
        self.shared.hurry.store(false, Ordering::Relaxed);
        self.set_slice(false);
        let mut heard: Vec<ToPage> = Vec::new();
        for message in self.ears.try_iter() {
            // A busy page doesn't have to catch up with every single step of the pointer.
            if let ToPage::Input(new, ..) = &message
                && let Some(ToPage::Input(old, ..)) = heard.last()
                && let (UiEventData::PointerMove(new), UiEventData::PointerMove(old)) =
                    (&new.data, &old.data)
                && new.id == old.id
            {
                heard.pop();
            }
            heard.push(message);
        }
        let mut busy = !heard.is_empty();
        for message in heard {
            self.hear(message);
        }
        let compact = !self.visibility.shown() && self.shared.memory_saver.load(Ordering::SeqCst);
        if compact != self.compact_video {
            self.compact_video = compact;
            self.page.set_compact_video(compact);
        }
        // Timers and answers come after the scripts that are there, like when a page loads at once.
        let first = self.page.run_first_scripts();
        if first == ScriptStep::Ran || self.page.poll(Some(Context::from_waker(&self.waker))) {
            busy = true;
            // Most timers of a page at rest change nothing.
            if first == ScriptStep::Ran || self.page.inner().changes() != self.seen {
                self.shared.dirty.store(true, Ordering::SeqCst);
            } else {
                self.is_unsure = true;
            }
        }
        busy | self.paint()
    }

    fn set_slice(&mut self, is_paused: bool) {
        let time = (self.cost * 4).clamp(SLICE, LONGEST_SLICE);
        self.page.set_slice(Slice {
            until: Instant::now() + time,
            hurry: Arc::clone(&self.shared.hurry),
            is_paused,
        });
    }

    fn hear(&mut self, message: ToPage) {
        match message {
            ToPage::Scroll(step, number) => {
                self.heard = number;
                let mut document = self.page.inner_mut();
                let by = match step {
                    Step::By(by) => by,
                    Step::To(to) => to - document.viewport_scroll().y,
                };
                document.scroll_viewport_by(0.0, -by);
                self.shared.dirty.store(true, Ordering::SeqCst);
            }
            ToPage::Input(mut event, at, step) => {
                if let Some(step) = step {
                    self.heard = step;
                    // Even if the page doesn't move. The window waits for the answer.
                    self.shared.dirty.store(true, Ordering::SeqCst);
                }
                // The window has another clock.
                let now = self.page.now().since_origin();
                event.timestamp = Timestamp::from_duration(now.saturating_sub(at.elapsed()));
                let scroll = self.page.inner().viewport_scroll();
                let coords = match &mut event.data {
                    UiEventData::PointerMove(event)
                    | UiEventData::PointerUp(event)
                    | UiEventData::PointerDown(event)
                    | UiEventData::PointerCancel(event)
                    | UiEventData::PointerLeave(event) => Some(&mut event.coords),
                    UiEventData::Wheel(event) => Some(&mut event.coords),
                    UiEventData::DragOver(event)
                    | UiEventData::DragLeave(event)
                    | UiEventData::Drop(event) => Some(&mut event.coords),
                    _ => None,
                };
                // The window doesn't know that its pixels aren't the page's.
                let zoom = self.view.zoom;
                if let Some(coords) = coords {
                    for at in [
                        &mut coords.page_x,
                        &mut coords.page_y,
                        &mut coords.client_x,
                        &mut coords.client_y,
                    ] {
                        *at /= zoom;
                    }
                    coords.page_x += scroll.x as f32;
                    coords.page_y += scroll.y as f32;
                }
                let drag = match &event.data {
                    UiEventData::DragOver(event) => Some(Arc::clone(&event.data_transfer)),
                    _ => None,
                };
                self.page.handle_ui_event(event);
                if let Some(drag) = drag {
                    *lock(&self.shared.effect) = drag.borrow().allowed_drop_effect();
                }
            }
            ToPage::View(view) => {
                {
                    let mut document = self.page.inner_mut();
                    let space = document.scrollbar_space;
                    let mut current = document.viewport_mut();
                    let (width, height) = view.window_size;
                    current.window_size = (width.saturating_sub(space), height);
                    current.hidpi_scale = view.hidpi_scale;
                    current.zoom = view.zoom;
                    current.color_scheme = view.color_scheme;
                }
                *lock(&self.shared.view) = Some(view.clone());
                self.page.zoom = view.zoom;
                self.resized |=
                    self.view.window_size != view.window_size || self.view.scale() != view.scale();
                self.view = view;
                self.page.attached();
                self.shared.dirty.store(true, Ordering::SeqCst);
            }
            ToPage::LeaveFullscreen => {
                self.page.leave_fullscreen();
                self.shared.dirty.store(true, Ordering::SeqCst);
            }
            ToPage::Find(words, step) => {
                self.page.find(&words, step);
                self.shared.dirty.store(true, Ordering::SeqCst);
            }
            ToPage::Edit(edit) => {
                let (key, code) = match edit {
                    Edit::Cut => ("x", Code::KeyX),
                    Edit::Copy => ("c", Code::KeyC),
                    Edit::Paste => ("v", Code::KeyV),
                    Edit::SelectAll => ("a", Code::KeyA),
                };
                // The same as the shortcut, so that scripts hear of it as well.
                let press = BlitzKeyEvent {
                    key: Key::Character(key.into()),
                    code,
                    modifiers: Modifiers::CONTROL,
                    location: Location::Standard,
                    is_auto_repeating: false,
                    is_composing: false,
                    state: KeyState::Pressed,
                    text: None,
                };
                let timestamp = self.page.now();
                let data = UiEventData::KeyDown(press);
                self.page.handle_ui_event(UiEvent { data, timestamp });
            }
            ToPage::Shown(shown) => {
                self.page.attached();
                if self.visibility.shown() != shown {
                    self.visibility = if shown {
                        Visibility::Shown
                    } else {
                        Visibility::Keeping(Instant::now())
                    };
                    self.page.set_shown(shown);
                    self.shared.dirty.store(true, Ordering::SeqCst);
                }
            }
        }
    }

    fn trim_hidden(&mut self) {
        let next = self.visibility.after_grace(
            Instant::now(),
            self.shared.memory_saver.load(Ordering::SeqCst),
        );
        if next == self.visibility {
            return;
        }
        if matches!(self.visibility, Visibility::Keeping(_)) {
            *lock(&self.shared.picture) = Arc::new(Picture {
                heard: self.heard,
                ..Picture::default()
            });
        }
        if next == Visibility::Sleeping {
            blitz_dom::node::forget_hidden_pixels();
            crate::memory::share_unused();
        }
        self.visibility = next;
    }

    /// Makes a new picture if something changed and the window has shown the last one.
    fn paint(&mut self) -> bool {
        let shown = self.visibility.shown();
        if !shown {
            self.trim_hidden();
        }
        let is_animating = shown && self.page.inner().is_animating();
        if !self.shared.dirty.load(Ordering::SeqCst) {
            let has_waited = |pace: Duration| self.resolved.elapsed() >= pace;
            let is_due = (is_animating && has_waited(self.animation_pace()))
                || (self.is_unsure && has_waited(UNSURE_PACE));
            if !is_due {
                return false;
            }
        }
        let is_unsure = std::mem::take(&mut self.is_unsure);
        if shown {
            if self.shared.waiting.load(Ordering::SeqCst) {
                return false;
            }
        } else if self.resolved.elapsed() < HIDDEN_PACE {
            return false;
        }
        let was_dirty = self.shared.dirty.swap(false, Ordering::SeqCst);
        if std::mem::take(&mut self.resized) {
            self.page.resized();
        }
        let begun = Instant::now();
        self.resolved = begun;
        // Scripts have had their turn. Events still reach them.
        self.set_slice(true);
        let now = self.page.now();
        self.page.resolve_and_settle(now, Some(&self.waker));
        let look = self.fit_bar(now);
        let changes = self.page.inner().changes();
        let looks_same = !was_dirty && !is_unsure && self.painted && self.seen == changes;
        self.seen = changes;
        if self.started.elapsed() > LOADING {
            self.named = None;
        }
        self.named = self.named.and_then(|at| self.page.go_to_named_place(at));
        if !shown {
            return true;
        }
        if !self.painted && self.started.elapsed() < PATIENCE {
            // Without its styles it would only be ugly for a moment.
            if self.page.inner().has_pending_critical_resources() {
                return true;
            }
            if !self.page.may_be_shown() {
                self.shared.dirty.store(true, Ordering::SeqCst);
                return false;
            }
        }
        let scale = self.view.scale_f64();
        let had_unseen = self.moves_unseen;
        let picture = {
            let mut document = self.page.inner_mut();
            let (width, height) = document.viewport().window_size;
            let visible = f64::from(height) / scale;
            let (at, from, to) = document.viewport_scroll_room();
            // Enough to go on scrolling while the page is busy.
            let margin = if to > from { f64::from(height) } else { 0.0 };
            let layers = blitz_paint::paint_layers(&mut document, width, height, margin);
            self.moves_unseen = layers.moves_unseen;
            if looks_same && had_unseen && self.moves_unseen {
                return true;
            }
            let parts = layers.parts.into_iter();
            Picture {
                parts: parts.map(|(part, still)| (Arc::new(part), still)).collect(),
                wheels: layers.wheels,
                place: Place {
                    at,
                    from,
                    to,
                    visible,
                    scale,
                },
                heard: self.heard,
                bar: look.map(|look| Look::new(&look, layers.back)),
            }
        };
        self.painted = true;
        self.shared.show(picture);
        self.cost = begun.elapsed();
        true
    }

    /// The time from one frame of an animation to the next. A spinner on a big page would take all
    /// of the thread's time otherwise.
    fn animation_pace(&self) -> Duration {
        if self.moves_unseen {
            return UNSEEN_PACE;
        }
        (self.cost * 3).min(ANIMATION_PACE)
    }

    /// Gives the page a scrollbar if it needs one, or takes it away.
    fn fit_bar(&mut self, now: Timestamp) -> Option<ScrollbarColor> {
        let space = (BAR * f64::from(self.view.hidpi_scale)).round() as u32;
        loop {
            let (look, had) = {
                let document = self.page.inner();
                (document.viewport_scrollbar(), document.scrollbar_space)
            };
            let wanted = if look.is_some() { space } else { 0 };
            let keeps = self.keeps_bar.is_some_and(|until| Instant::now() < until);
            if wanted == had || (wanted == 0 && keeps && self.page.inner().fullscreen.is_none()) {
                return look;
            }
            if wanted > 0 {
                // Content that only fits next to a scrollbar would make it come and go.
                self.keeps_bar = Some(Instant::now() + SETTLED);
            }
            self.page.inner_mut().set_scrollbar_space(wanted);
            self.page.resolve_and_settle(now, Some(&self.waker));
        }
    }

    fn rest(&self) {
        let shown = self.visibility.shown();
        let hidden_change = !shown && self.shared.dirty.load(Ordering::SeqCst);
        let waits_for_styles = !self.painted && shown;
        // The window wakes the page when it has shown the last picture.
        let is_animating = shown
            && !self.shared.waiting.load(Ordering::SeqCst)
            && self.page.inner().is_animating();
        let left = |pace: Duration| {
            let left = pace.saturating_sub(self.resolved.elapsed());
            left.max(Duration::from_millis(1))
        };
        thread::park_timeout(match () {
            () if hidden_change => HIDDEN_PACE,
            () if waits_for_styles => Duration::from_millis(100),
            () if is_animating => left(self.animation_pace()),
            () if self.is_unsure => left(UNSURE_PACE),
            () if self.page.has_garbage() => page::QUIET,
            // Input, visibility changes, timers, replies and closing unpark this thread.
            // With the pixels retired, there is no expiry to poll for.
            () if self.visibility == Visibility::Sleeping && self.page.finished_starting() => {
                return thread::park();
            }
            () => REST,
        });
    }

    fn run(&mut self) {
        while !self.shared.over.load(Ordering::SeqCst) {
            let busy = self.turn();
            canvas::empty_queue();
            if !busy {
                self.rest();
            }
        }
    }
}

/// Opens a page on a new thread, which ends when nobody needs the page any more.
pub async fn load(request: Request, from: Option<Url>, around: Surroundings) -> Loaded {
    let url = request.url.clone();
    let shared = Shared::new(Arc::clone(&around.shell));
    let (line, ears) = channel();
    let view = PageView::new(
        line,
        Arc::clone(&shared),
        Arc::clone(&around.picker),
        around.tab,
        around.fonts.clone(),
    );
    let remote = Remote {
        line: view.line.clone(),
        shared: Arc::clone(&view.shared),
    };
    let (tell, told) = oneshot::channel();
    run_apart(
        Start::Visit(Box::new(request), from),
        around,
        shared,
        ears,
        Some(tell),
    );
    let facts = told.await.unwrap_or_else(|_| Facts {
        saving: false,
        title: "Windows can't start another thread".to_owned(),
        icon: None,
        url,
        worked: false,
    });
    Loaded {
        saving: facts.saving,
        remote,
        document: SubDocumentAttr::new(view),
        title: facts.title,
        icon: facts.icon,
        url: facts.url,
        worked: facts.worked,
    }
}

fn run_apart(
    start: Start,
    around: Surroundings,
    shared: Arc<Shared>,
    ears: Receiver<ToPage>,
    tell: Option<oneshot::Sender<Facts>>,
) {
    let runtime = Handle::current();
    // This only fails when Windows is out of memory. `load` notices that nobody answers.
    let _ = thread::Builder::new()
        .name("page".into())
        .stack_size(STACK)
        .spawn(move || {
            let inside = runtime.enter();
            let com = Com::enter();
            live(start, around, shared, ears, tell);
            drop(com);
            drop(inside);
        });
}

/// The whole life of a page. If it crashes, a page that says so takes its place.
fn live(
    start: Start,
    around: Surroundings,
    shared: Arc<Shared>,
    ears: Receiver<ToPage>,
    tell: Option<oneshot::Sender<Facts>>,
) {
    let waker = Waker::from(Arc::new(Wakes(thread::current())));
    *lock(&shared.waker) = Some(waker.clone());
    let is_first = matches!(start, Start::Visit(..));
    let url = start.url().clone();
    let mut again = around.clone();
    let mut tell = tell;
    let ears = Rc::new(ears);
    let life = catch_unwind(AssertUnwindSafe(|| {
        let view = around.view.clone();
        let shell = Arc::new(PageShell(Arc::clone(&shared)));
        let (mut page, mut facts) = Handle::current().block_on(page::open(start, around, shell));
        if tell.is_none() {
            page.attached();
        }
        page.wake_with(&waker);
        let mut runner = Runner {
            page,
            ears: Rc::clone(&ears),
            shared: Arc::clone(&shared),
            waker,
            view,
            resized: false,
            visibility: Visibility::Shown,
            compact_video: false,
            started: Instant::now(),
            painted: false,
            resolved: Instant::now(),
            seen: 0,
            is_unsure: false,
            moves_unseen: false,
            heard: 0,
            cost: Duration::ZERO,
            named: Some(0.0),
            keeps_bar: None,
        };
        // The page before it stays until there is something to show.
        while !runner.painted && !shared.over.load(Ordering::SeqCst) {
            if !runner.turn() {
                runner.rest();
            }
        }
        if let Some(tell) = tell.take() {
            if facts.worked {
                // Its first scripts may have changed them.
                runner.page.title().clone_into(&mut facts.title);
                facts.icon = runner.page.icon();
            }
            // It fails when somebody has gone on to another page.
            let _ = tell.send(facts);
        }
        runner.run();
    }));
    let Some(ears) = Rc::into_inner(ears) else {
        return;
    };
    if life.is_err() && is_first && !shared.over.load(Ordering::SeqCst) {
        if let Some(view) = lock(&shared.view).take() {
            again.view = view;
        }
        shared.waiting.store(false, Ordering::SeqCst);
        shared.dirty.store(true, Ordering::SeqCst);
        run_apart(Start::Crashed(url), again, shared, ears, tell);
    }
}

/// Pictures go from the page's thread to the window's.
const _: fn() = || {
    fn crosses_threads<T: Send + Sync>() {}
    crosses_threads::<Picture>();
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_saver_respects_quick_switches_and_live_settings() {
        let start = Instant::now();
        let keeping = Visibility::Keeping(start);
        let end = start + KEPT;
        assert_eq!(keeping.after_grace(start, true), keeping);
        assert_eq!(Visibility::Shown.after_grace(end, true), Visibility::Shown);
        assert_eq!(keeping.after_grace(end, false), Visibility::Hidden);
        assert_eq!(keeping.after_grace(end, true), Visibility::Sleeping);
        assert_eq!(
            Visibility::Hidden.after_grace(end, true),
            Visibility::Sleeping
        );
        assert_eq!(
            Visibility::Sleeping.after_grace(end, false),
            Visibility::Hidden
        );
    }

    #[test]
    #[ignore = "waits for the real hidden tab grace period"]
    fn memory_saver_wakes_for_timer_and_restores_form() {
        let url = Url::parse(&format!(
            "data:text/html,<title>ready</title><input id='field'><script>
            const field = document.getElementById('field');
            document.addEventListener('visibilitychange', () => {{
                if (document.hidden) {{
                    field.value = 'draft';
                    setTimeout(() => document.title = 'timer', {});
                }} else {{
                    setTimeout(() => document.title = field.value, 0);
                }}
            }});</script>",
            KEPT.as_millis() + 3000
        ))
        .unwrap();
        run_tab_test(url, |show, wait_for, empty| {
            show(false);
            wait_for("timer", KEPT + Duration::from_secs(10));
            assert!(empty());
            show(true);
            wait_for("draft", Duration::from_secs(5));
        });
    }

    #[test]
    #[ignore = "needs a local CRUST_TEST_FMP4 clip and Windows Media Foundation"]
    fn background_video_starts_hidden() {
        use base64::Engine;
        let data = std::fs::read(std::env::var_os("CRUST_TEST_FMP4").unwrap()).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(data);
        let html = r#"<title>start</title><video muted></video><script>
            const video = document.querySelector('video');
            const source = new MediaSource();
            source.addEventListener('sourceopen', () => {
                const buffer = source.addSourceBuffer('video/mp4; codecs="avc1.42C00B"');
                buffer.addEventListener('updateend', () => {
                    source.duration = 70;
                    video.play();
                }, { once: true });
                buffer.appendBuffer(Uint8Array.from(atob('DATA'), c => c.charCodeAt(0)));
            });
            const startHidden = () => {
                if (document.hidden && !video.hasAttribute('src')) video.src = URL.createObjectURL(source);
            };
            document.addEventListener('visibilitychange', startHidden);
            startHidden();
            setInterval(() => {
                if (video.currentTime < 1) return;
                const count = video.getVideoPlaybackQuality().totalVideoFrames;
                if (document.hidden && count === 0) document.title = 'started hidden';
                if (!document.hidden && count >= 2) document.title = 'showing';
            }, 200);
        </script>"#.replace("DATA", &encoded);
        let url = Url::parse(&format!("data:text/html,{html}")).unwrap();
        run_tab_test(url, |show, wait_for, _| {
            show(false);
            wait_for("started hidden", Duration::from_secs(12));
            show(true);
            wait_for("showing", Duration::from_secs(8));
        });
    }

    /// Use a local 70 second fragmented H.264 MP4 with one keyframe per second.
    #[test]
    #[ignore = "needs a local CRUST_TEST_FMP4 clip and Windows Media Foundation"]
    fn background_video_trims_and_resumes() {
        use base64::Engine;
        let data = std::fs::read(std::env::var_os("CRUST_TEST_FMP4").unwrap()).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(data);
        let html = r#"<title>start</title><video muted></video><script>
            const video = document.querySelector('video');
            const source = new MediaSource();
            const bytes = Uint8Array.from(atob('DATA'), c => c.charCodeAt(0));
            let buffer, updates = 0, hiddenOnce = false, parked = null, frames = 0;
            let snapshot = false, sampled = null;
            source.addEventListener('sourceopen', () => {
                buffer = source.addSourceBuffer('video/mp4; codecs="avc1.42C00B"');
                buffer.addEventListener('updateend', () => {
                    if (++updates === 1) {
                        source.duration = 70;
                        video.currentTime = 30;
                    }
                });
                buffer.appendBuffer(bytes);
            });
            video.src = URL.createObjectURL(source);
            setInterval(() => {
                if (!buffer || !buffer.buffered.length) return;
                const start = buffer.buffered.start(0), end = buffer.buffered.end(0);
                if (!hiddenOnce && !document.hidden && video.readyState >= 2 && !video.seeking &&
                    video.currentTime >= 29 && start < 1 && end > 65) document.title = 'ready';
                if (document.hidden && start >= 18 && start < 30 && end >= 44 && end < 47 && updates === 1) {
                    hiddenOnce = true;
                    document.title = 'trimmed';
                }
                if (hiddenOnce && !document.hidden && video.currentTime > 31 && updates === 2 && end > 65) {
                    const count = video.getVideoPlaybackQuality().totalVideoFrames;
                    if (parked === null) document.title = 'resumed';
                    else if (count > frames + 1) {
                        snapshot = true;
                        document.title = 'visible frames';
                    }
                }
                if (document.hidden && updates === 2 && !video.paused) {
                    const count = video.getVideoPlaybackQuality().totalVideoFrames;
                    if (snapshot) {
                        if (sampled === null) {
                            const ctx = document.createElement('canvas').getContext('2d');
                            ctx.drawImage(video, 0, 0);
                            if (ctx.getImageData(1, 1, 1, 1).data[3] === 255) sampled = count;
                        } else if (count > sampled) document.title = 'canvas frame';
                    } else if (parked === null) {
                        parked = video.currentTime;
                        frames = count;
                    } else if (video.currentTime > parked + 1 && count === frames) {
                        document.title = 'clock only';
                    }
                }
            }, 200);
            document.addEventListener('visibilitychange', () => {
                if (!document.hidden && hiddenOnce && updates === 1) {
                    buffer.appendWindowStart = 45;
                    buffer.appendBuffer(bytes);
                    video.play();
                }
            });
        </script>"#.replace("DATA", &encoded);
        let url = Url::parse(&format!("data:text/html,{html}")).unwrap();
        run_tab_test(url, |show, wait_for, _| {
            show(true);
            wait_for("ready", Duration::from_secs(15));
            show(false);
            wait_for("trimmed", Duration::from_secs(8));
            show(true);
            wait_for("resumed", Duration::from_secs(8));
            show(false);
            wait_for("clock only", Duration::from_secs(8));
            show(true);
            wait_for("visible frames", Duration::from_secs(8));
            show(false);
            wait_for("canvas frame", Duration::from_secs(8));
        });
    }

    fn run_tab_test(
        url: Url,
        check: impl FnOnce(&dyn Fn(bool), &mut dyn FnMut(&str, Duration), &dyn Fn() -> bool),
    ) {
        use crate::{
            downloads::Downloads,
            net::Net,
            page::{Order, Orders},
            settings::Store,
            shelf::Shelves,
            shields::Shields,
        };
        use blitz_traits::{net::NetWaker, shell::ColorScheme};

        struct Window;
        impl ShellProvider for Window {}
        impl NetWaker for Window {
            fn wake(&self, _: usize) {}
        }

        let _ = rustls_graviola::default_provider().install_default();
        crate::tools::give_to_pages();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _inside = rt.enter();
        let store = Arc::new(Store::open(None));
        let net = Net::new(
            rt.handle().clone(),
            Arc::new(Window),
            Arc::new(Shields::open(None, None)),
            Arc::new(Downloads::new(Arc::clone(&store), false)),
            None,
        );
        let (orders, mut inbox) = tokio::sync::mpsc::unbounded_channel();
        let around = Surroundings {
            net,
            store,
            shelves: Arc::new(Shelves::open(None)),
            picker: Arc::default(),
            fonts: FontContext::default(),
            shell: Arc::new(Window),
            orders: Orders(orders),
            view: Viewport::new(800, 600, 1.0, ColorScheme::Light),
            tab: 1,
            turn: 1,
        };
        let loaded = rt.block_on(load(Request::get(url), None, around));
        assert!(loaded.worked);
        let remote = &loaded.remote;
        let show = |shown| {
            remote.shared.waiting.store(false, Ordering::SeqCst);
            remote.line.send(ToPage::Shown(shown)).unwrap();
            remote.shared.wake();
        };
        let mut wait_for = |wanted: &str, limit: Duration| {
            let until = Instant::now() + limit;
            while Instant::now() < until {
                if let Ok((_, Order::Rename { title, .. })) = inbox.try_recv()
                    && title == wanted
                {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            panic!("page failed to report {wanted}");
        };
        remote.set_memory_saver(true);
        check(&show, &mut wait_for, &|| {
            lock(&remote.shared.picture).parts.is_empty()
        });
    }
}
