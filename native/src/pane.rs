//! Runs each page on a thread of its own, so that a busy page never holds up the window.
//!
//! The window has a [`PageView`] where the page is shown. It sends the page what the user does, and
//! shows the last picture that the page made of itself. Everything else about a page — its scripts,
//! styles and layout — stays on the page's thread, where it is made, used and dropped.

use crate::canvas;
use crate::media::Com;
use crate::page::{self, Facts, Loaded, Page, Picker, Start, Surroundings};
use anyrender::Scene;
use blitz_dom::{BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, FontContext};
use blitz_traits::events::{
    BlitzDataTransfer, BlitzDragDataStoreMode, BlitzDragOperation, BlitzKeyEvent,
    DataTransferItemKind, KeyState, UiEvent, UiEventData,
};
use blitz_traits::net::{Request, Url};
use blitz_traits::shell::{ClipboardError, ShellProvider, Viewport};
use blitz_traits::time::Timestamp;
use dioxus_native::SubDocumentAttr;
use dioxus_native::prelude::{Code, Key, Location, Modifiers};
use dioxus_native::winit::cursor::CursorIcon;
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
/// How often a hidden page that changes works out its layout.
const HIDDEN_PACE: Duration = Duration::from_secs(1);
/// How long the picture of a hidden page is kept, for when somebody comes right back.
const KEPT: Duration = Duration::from_secs(20);
/// How long a new page may wait for its style sheets before it's shown without them.
const PATIENCE: Duration = Duration::from_secs(2);

/// What the window tells a page.
enum ToPage {
    Input(UiEvent, Instant),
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
    picture: Mutex<Arc<Scene>>,
    /// The window hasn't shown the last picture yet, so there is no use for another one.
    waiting: AtomicBool,
    /// Something changed since the last picture.
    dirty: AtomicBool,
    /// Nobody needs the page any more.
    over: AtomicBool,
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
            waiting: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
            over: AtomicBool::new(false),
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

    fn show(&self, scene: Scene) {
        *lock(&self.picture) = Arc::new(scene);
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
        }
    }

    fn tell(&self, message: ToPage) {
        // This only fails when the page is gone, and then there's nobody to tell.
        let _ = self.line.send(message);
        self.shared.wake();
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
        let event = detach(event, &self.shared);
        self.tell(ToPage::Input(event, Instant::now()));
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

    fn picture(&self) -> Option<Arc<Scene>> {
        self.sync();
        let picture = Arc::clone(&lock(&self.shared.picture));
        if self.shared.waiting.swap(false, Ordering::SeqCst) {
            self.shared.wake();
        }
        Some(picture)
    }

    fn cursor(&self) -> Option<Option<CursorIcon>> {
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

/// Runs a page on its thread.
struct Runner {
    page: Page,
    ears: Rc<Receiver<ToPage>>,
    shared: Arc<Shared>,
    waker: Waker,
    view: Viewport,
    /// The page has another size, and its scripts don't know yet.
    resized: bool,
    shown: bool,
    /// When it was hidden, as long as its last picture is still there.
    hidden_since: Option<Instant>,
    started: Instant,
    painted: bool,
    resolved: Instant,
}

impl Runner {
    /// Says whether there was anything to do.
    fn turn(&mut self) -> bool {
        let mut heard: Vec<ToPage> = Vec::new();
        for message in self.ears.try_iter() {
            // A busy page doesn't have to catch up with every single step of the pointer.
            if let ToPage::Input(new, _) = &message
                && let Some(ToPage::Input(old, _)) = heard.last()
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
        if self.page.poll(Some(Context::from_waker(&self.waker))) {
            busy = true;
            self.shared.dirty.store(true, Ordering::SeqCst);
        }
        busy | self.paint()
    }

    fn hear(&mut self, message: ToPage) {
        match message {
            ToPage::Input(mut event, at) => {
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
                    let mut current = document.viewport_mut();
                    current.window_size = view.window_size;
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
                if self.shown != shown {
                    self.shown = shown;
                    self.hidden_since = (!shown).then(Instant::now);
                    self.page.set_shown(shown);
                    self.shared.dirty.store(true, Ordering::SeqCst);
                }
            }
        }
    }

    /// Makes a new picture if something changed and the window has shown the last one.
    fn paint(&mut self) -> bool {
        if self.hidden_since.is_some_and(|at| at.elapsed() > KEPT) {
            // All images it shows are part of it.
            self.hidden_since = None;
            *lock(&self.shared.picture) = Arc::default();
        }
        let is_animating = self.shown && self.page.inner().is_animating();
        if !is_animating && !self.shared.dirty.load(Ordering::SeqCst) {
            return false;
        }
        if self.shown {
            if self.shared.waiting.load(Ordering::SeqCst) {
                return false;
            }
        } else if self.resolved.elapsed() < HIDDEN_PACE {
            return false;
        }
        self.shared.dirty.store(false, Ordering::SeqCst);
        if std::mem::take(&mut self.resized) {
            self.page.resized();
        }
        self.resolved = Instant::now();
        let now = self.page.now();
        self.page.resolve_and_settle(now, Some(&self.waker));
        if !self.shown {
            return true;
        }
        if !self.painted
            && self.page.inner().has_pending_critical_resources()
            && self.started.elapsed() < PATIENCE
        {
            // Without its styles it would only be ugly for a moment.
            return true;
        }
        let mut scene = Scene::new();
        let (width, height) = self.view.window_size;
        blitz_paint::paint_scene(
            &mut scene,
            &mut self.page.inner_mut(),
            1.0,
            width,
            height,
            0,
            0,
        );
        self.painted = true;
        self.shared.show(scene);
        true
    }

    fn rest(&self) {
        let hidden_change = !self.shown && self.shared.dirty.load(Ordering::SeqCst);
        let waits_for_styles = !self.painted && self.shown;
        thread::park_timeout(match () {
            () if hidden_change => HIDDEN_PACE,
            () if waits_for_styles => Duration::from_millis(100),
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
        let (mut page, facts) = Handle::current().block_on(page::open(start, around, shell));
        if tell.is_none() {
            page.attached();
        }
        let mut runner = Runner {
            page,
            ears: Rc::clone(&ears),
            shared: Arc::clone(&shared),
            waker,
            view,
            resized: false,
            shown: true,
            hidden_since: None,
            started: Instant::now(),
            painted: false,
            resolved: Instant::now(),
        };
        // The page before it stays until there is something to show.
        while !runner.painted && !shared.over.load(Ordering::SeqCst) {
            if !runner.turn() {
                runner.rest();
            }
        }
        if let Some(tell) = tell.take() {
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
    crosses_threads::<Scene>();
};
