//! Video and sound. Windows has a player that follows the rules of HTML, with everything it
//! takes to decode them. This connects it to pages, and `web/media.js` does the rest.

mod drm;
mod feed;
mod screen;
mod source;

use crate::bridge::Postman;
use crate::canvas::sheet::{Picture, Pixels};
use crate::canvas::{Work, function, picture_in, shown};
use crate::net::{Failure, Net};
use blitz_traits::net::Url;
use blitz_traits::shell::ShellProvider;
use blitz_vibey_script::{document_of, node_of};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::JsArray;
use boa_engine::{
    Context, JsArgs, JsData, JsError, JsNativeError, JsResult, JsString, JsValue, js_string,
};
use boa_gc::{Finalize, Trace};
use feed::{Feed, Reel};
use screen::Screen;
use serde_json::json;
pub use source::look_ahead;
use source::{Desk, Slot};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};
use tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation as mf;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IStream,
};
use windows_core::{BSTR, HSTRING, Interface, Result, implement};

/// How long to look for new frames after something happened, such as a jump while it's paused.
const LINGER: Duration = Duration::from_secs(1);
/// How long a script waits for a larger frame at most.
const FOR_A_FRAME: Duration = Duration::from_millis(100);
const BETWEEN_FRAMES: Duration = Duration::from_millis(4);

/// Optional diagnostics use a monotonic clock and numeric player IDs only.
/// Avoid panicking across Windows callbacks if the log pipe closes.
static TRACE_START: LazyLock<Option<Instant>> =
    LazyLock::new(|| std::env::var_os("CRUST_MEDIA_TRACE").map(|_| Instant::now()));

/// Script fetches and playback share the same diagnostic clock.
pub fn trace_fetch(page: u64, id: u64, detail: std::fmt::Arguments<'_>) {
    use std::io::Write;
    if let Some(start) = *TRACE_START {
        let ms = start.elapsed().as_millis();
        let _ = writeln!(
            std::io::stderr().lock(),
            "fetch {ms}ms page={page} id={id} {detail}"
        );
    }
}

fn trace(player: u64, detail: std::fmt::Arguments<'_>) {
    use std::io::Write;
    if let Some(start) = *TRACE_START {
        let ms = start.elapsed().as_millis();
        let _ = writeln!(
            std::io::stderr().lock(),
            "media {ms}ms player={player} {detail}"
        );
    }
}

/// The events of pages, by the numbers that Windows gives them.
const EVENTS: [&str; 22] = [
    "loadstart",
    "progress",
    "suspend",
    "abort",
    "error",
    "emptied",
    "stalled",
    "play",
    "pause",
    "loadedmetadata",
    "loadeddata",
    "waiting",
    "playing",
    "canplay",
    "canplaythrough",
    "seeking",
    "seeked",
    "timeupdate",
    "ended",
    "ratechange",
    "durationchange",
    "volumechange",
];

/// What belongs to one page.
struct Room {
    postman: Postman,
    players: HashMap<u64, Weak<Player>>,
}

static ROOMS: LazyLock<Mutex<HashMap<u64, Room>>> = LazyLock::new(Mutex::default);

fn rooms() -> MutexGuard<'static, HashMap<u64, Room>> {
    ROOMS.lock().expect("no panics while held")
}

/// From now on, a page may play things.
pub fn enter(page: u64, postman: Postman) {
    let players = HashMap::new();
    rooms().insert(page, Room { postman, players });
}

/// The page is gone, and so are its sounds.
pub fn leave(page: u64) {
    let room = rooms().remove(&page);
    let players = room.into_iter().flat_map(|room| room.players.into_values());
    for player in players.filter_map(|player| player.upgrade()) {
        player.stop();
    }
}

/// Loads a file for a player.
pub async fn load(net: Arc<Net>, page: Url, room: u64, player: u64, address: Url) {
    let feed = Feed::open(net, address.clone(), page).await;
    let (found, postman) = {
        let rooms = rooms();
        let Some(room) = rooms.get(&room) else {
            return;
        };
        let found = room.players.get(&player).and_then(Weak::upgrade);
        (found, room.postman.clone())
    };
    // Scripts may have changed their mind since.
    let wanted = |player: &Arc<Player>| player.shared.lock().address == address.as_str();
    let Some(found) = found.filter(wanted) else {
        return;
    };
    match feed {
        Ok(feed) => found.shared.give(feed),
        Err(error) => {
            postman.say(json!({ "media": player, "event": "broken" }));
            if !matches!(error, Failure::Blocked) {
                eprintln!("{address} can't be played: {error}");
            }
        }
    }
}

/// One player. It can be used from any thread.
pub struct Player {
    number: u64,
    engine: mf::IMFMediaEngineEx,
    pub shared: Arc<Shared>,
    postman: Postman,
    /// Where it finds its next source, if a page makes that itself.
    slot: Slot,
}

// SAFETY: Microsoft documents the media engine as free-threaded.
unsafe impl Send for Player {}
// SAFETY: as above.
unsafe impl Sync for Player {}

/// What the page, the window and the thread of a player have in common.
pub struct Shared {
    state: Mutex<State>,
    news: Condvar,
    /// There's something that the window hasn't shown yet.
    pub fresh: AtomicBool,
    /// Count of decoded video frames transferred for `getVideoPlaybackQuality()`.
    pub frames: AtomicU64,
    /// Estimated skipped presentation intervals during playback.
    pub dropped: AtomicU64,
    shell: Arc<dyn ShellProvider>,
}

#[derive(Default)]
pub struct State {
    /// What it was told to play last.
    address: String,
    /// How often the page has loaded something, and for which of those times the player has got
    /// its last source.
    turn: u64,
    opened: u64,
    /// A file that still has to be handed over.
    next: Option<Arc<Feed>>,
    /// The file it plays.
    now: Option<Arc<Feed>>,
    until: Option<Instant>,
    stopped: bool,
    pub size: Option<(u32, u32)>,
    /// How large the window shows it.
    shown: Option<(u32, u32)>,
    /// Scripts want frames as they are, not as they're shown.
    whole: bool,
    /// A canvas may keep requesting frames, but one snapshot should not keep
    /// a hidden tab copying every frame for the rest of the video.
    canvas_until: Option<Instant>,
    /// The page hands it over in pieces.
    in_pieces: bool,
    compact: bool,
    /// A hidden player can have advanced without transferring its latest frame.
    refresh_frame: bool,
    pub frame: Option<Arc<Pixels>>,
    /// Shares the displayed pixels. Keep it here so hiding can release both references.
    displayed: Option<peniko::ImageData>,
    pub poster: Option<Arc<Pixels>>,
}

impl State {
    fn clear_frame(&mut self) {
        self.frame = None;
        self.displayed = None;
    }

    fn rest_frame(&mut self) -> bool {
        if !self.compact
            || self
                .canvas_until
                .is_some_and(|until| until > Instant::now())
        {
            return false;
        }
        self.clear_frame();
        self.refresh_frame = true;
        true
    }
}

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no panics while held")
    }

    fn give(&self, feed: Arc<Feed>) {
        let mut state = self.lock();
        feed.compact(state.compact);
        state.next = Some(feed);
        self.news.notify_all();
    }

    /// Looks for new frames for a moment.
    fn linger(&self) {
        self.lock().until = Some(Instant::now() + LINGER);
        self.news.notify_all();
    }

    pub fn redraw(&self) {
        if !self.fresh.swap(true, Ordering::Relaxed) {
            self.shell.request_redraw();
        }
    }
}

/// Hears what happens to a player.
#[implement(mf::IMFMediaEngineNotify)]
struct Ear {
    id: u64,
    /// The load that its news belong to.
    turn: AtomicU64,
    postman: Postman,
    shared: Arc<Shared>,
}

impl mf::IMFMediaEngineNotify_Impl for Ear_Impl {
    fn EventNotify(&self, event: u32, first: usize, second: u32) -> Result<()> {
        let name = (event as usize).checked_sub(1);
        let name = name.and_then(|at| EVENTS.get(at)).copied().unwrap_or("");
        if !matches!(name, "timeupdate" | "progress" | "suspend") {
            self.shared.linger();
        }
        if name == "loadstart" {
            let opened = self.shared.lock().opened;
            self.turn.store(opened, Ordering::Relaxed);
        }
        if !name.is_empty() {
            let turn = self.turn.load(Ordering::Relaxed);
            if TRACE_START.is_some() {
                let total = self.shared.frames.load(Ordering::Relaxed);
                let dropped = self.shared.dropped.load(Ordering::Relaxed);
                trace(
                    self.id,
                    format_args!("turn={turn} {name} total={total} estimated_drops={dropped}"),
                );
                if name == "error" {
                    trace(self.id, format_args!("code={first} extended={second:#x}"));
                }
            }
            let message = json!({ "media": self.id, "event": name, "turn": turn });
            self.postman.say(message);
        }
        Ok(())
    }
}

impl Player {
    fn new(
        id: u64,
        postman: Postman,
        sound_only: bool,
        shell: Arc<dyn ShellProvider>,
    ) -> Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            news: Condvar::new(),
            fresh: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            shell,
        });
        let slot = Slot::default();
        let ear = Ear {
            id,
            turn: AtomicU64::new(0),
            postman: postman.clone(),
            shared: Arc::clone(&shared),
        };
        let ear: mf::IMFMediaEngineNotify = ear.into();
        // SAFETY: plain calls into Windows, with objects that live long enough.
        let engine = unsafe {
            let maker = maker()?;
            let mut wishes = None;
            mf::MFCreateAttributes(&raw mut wishes, 4)?;
            let wishes = wishes.ok_or_else(windows_core::Error::empty)?;
            wishes.SetUnknown(&mf::MF_MEDIA_ENGINE_CALLBACK, &ear)?;
            let desk: mf::IMFMediaEngineExtension = Desk(Arc::clone(&slot)).into();
            wishes.SetUnknown(&mf::MF_MEDIA_ENGINE_EXTENSION, &desk)?;
            let format = DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32;
            wishes.SetUINT32(&mf::MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, format)?;
            if let (false, Some(painter)) = (sound_only, PAINTER.as_ref()) {
                wishes.SetUnknown(&mf::MF_MEDIA_ENGINE_DXGI_MANAGER, &painter.manager)?;
            }
            let sound = mf::MF_MEDIA_ENGINE_AUDIOONLY.0 as u32;
            maker.CreateInstance(if sound_only { sound } else { 0 }, &wishes)?
        };
        let engine: mf::IMFMediaEngineEx = engine.cast()?;
        let projector = Projector {
            engine: engine.clone(),
            shared: Arc::clone(&shared),
            easel: None,
            last: -1,
            step: 0,
            waits: None,
            pushes: 0,
        };
        let thread = thread::Builder::new().name("crust-media".to_owned());
        let thread = thread.spawn(move || projector.run());
        thread.map_err(|_| windows_core::Error::empty())?;
        Ok(Self {
            number: id,
            engine,
            shared,
            postman,
            slot,
        })
    }

    /// Ends it for good.
    fn stop(&self) {
        let feeds = {
            let mut state = self.shared.lock();
            state.stopped = true;
            [state.next.take(), state.now.take()]
        };
        // Windows waits for its reads, so those have to end first.
        feeds.iter().flatten().for_each(|feed| feed.close());
        self.shared.news.notify_all();
        // SAFETY: this may happen more than once.
        let _ = unsafe { self.engine.Shutdown() };
    }

    pub fn is_paused(&self) -> bool {
        // SAFETY: a plain question.
        unsafe { self.engine.IsPaused().as_bool() }
    }

    pub fn toggle(&self) {
        // SAFETY: plain calls.
        let _ = unsafe {
            if self.is_paused() {
                self.engine.Play()
            } else {
                self.engine.Pause()
            }
        };
    }

    /// Where it is, and how long it is, in seconds.
    pub fn times(&self) -> (f64, f64) {
        // SAFETY: plain questions.
        unsafe { (self.engine.GetCurrentTime(), self.engine.GetDuration()) }
    }

    pub fn jump(&self, to: f64) {
        // SAFETY: a plain call.
        let _ = unsafe { self.engine.SetCurrentTime(to) };
    }

    /// The size of the video, or zeros.
    fn size(&self) -> (u32, u32) {
        size_of(&self.engine).unwrap_or_default()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

fn size_of(engine: &mf::IMFMediaEngineEx) -> Option<(u32, u32)> {
    let (mut width, mut height) = (0, 0);
    // SAFETY: both pointers are to variables that live here.
    let got = unsafe { engine.GetNativeVideoSize(Some(&raw mut width), Some(&raw mut height)) };
    (got.is_ok() && width > 0 && height > 0).then_some((width, height))
}

/// Windows' parts for media need COM on each thread that makes one.
pub struct Com(bool);

impl Com {
    pub fn enter() -> Self {
        // SAFETY: undone on the same thread, when this is dropped.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: it worked in `enter`.
            unsafe { CoUninitialize() }
        }
    }
}

/// Starts the part of Windows that plays things, and returns what makes players.
fn maker() -> Result<mf::IMFMediaEngineClassFactory> {
    static STARTED: LazyLock<Result<()>> = LazyLock::new(|| {
        // SAFETY: called once, before anything else of it.
        unsafe { mf::MFStartup(mf::MF_VERSION, mf::MFSTARTUP_FULL) }
    });
    STARTED.clone()?;
    let kind = &mf::CLSID_MFMediaEngineClassFactory;
    // SAFETY: the page's thread has COM.
    unsafe { CoCreateInstance(kind, None, CLSCTX_INPROC_SERVER) }
}

/// The graphics card, for decoding.
struct Painter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    manager: mf::IMFDXGIDeviceManager,
}

// SAFETY: the device is told to expect several threads.
unsafe impl Send for Painter {}
// SAFETY: as above.
unsafe impl Sync for Painter {}

static PAINTER: LazyLock<Option<Painter>> = LazyLock::new(|| {
    let mut kinds = [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP].into_iter();
    kinds.find_map(|kind| {
        let (mut device, mut context) = (None, None);
        // SAFETY: all pointers are to variables that live here.
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )
            .ok()?;
            let (device, context) = (device?, context?);
            let threads: ID3D11Multithread = device.cast().ok()?;
            let _ = threads.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            mf::MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager).ok()?;
            let manager = manager?;
            manager.ResetDevice(&device, token).ok()?;
            Some(Painter {
                device,
                context,
                manager,
            })
        }
    })
});

/// Where a frame is drawn, and where it can be read.
struct Easel {
    size: (u32, u32),
    canvas: ID3D11Texture2D,
    copy: ID3D11Texture2D,
}

impl Easel {
    fn new(painter: &Painter, size: (u32, u32)) -> Result<Self> {
        let canvas = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            ..D3D11_TEXTURE2D_DESC::default()
        };
        let copy = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..canvas
        };
        let make = |kind: &D3D11_TEXTURE2D_DESC| {
            let mut made = None;
            // SAFETY: both pointers are to variables that live here.
            unsafe {
                let device = &painter.device;
                device.CreateTexture2D(kind, None, Some(&raw mut made))?;
            }
            made.ok_or_else(windows_core::Error::empty)
        };
        let (canvas, copy) = (make(&canvas)?, make(&copy)?);
        Ok(Self { size, canvas, copy })
    }

    /// Copies the frame that should be seen now.
    fn paint(&self, painter: &Painter, engine: &mf::IMFMediaEngineEx) -> Option<Pixmap> {
        let (width, height) = self.size;
        let place = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let border = mf::MFARGB::default();
        let mut data = vec![0; width as usize * height as usize * 4];
        // SAFETY: the mapped memory has `height` rows of at least `width` pixels.
        unsafe {
            let border = Some(&raw const border);
            let canvas = &self.canvas;
            let drawn = engine.TransferVideoFrame(canvas, None, &raw const place, border);
            drawn.ok()?;
            painter.context.CopyResource(&self.copy, canvas);
            let mut mapped = std::mem::zeroed();
            let into = Some(&raw mut mapped);
            let context = &painter.context;
            context.Map(&self.copy, 0, D3D11_MAP_READ, 0, into).ok()?;
            for (at, to) in data.chunks_exact_mut(width as usize * 4).enumerate() {
                let start = mapped.pData.cast::<u8>().add(at * mapped.RowPitch as usize);
                let from = std::slice::from_raw_parts(start, to.len());
                let pixels = to.as_chunks_mut::<4>().0.iter_mut();
                for (to, &[blue, green, red, _]) in pixels.zip(from.as_chunks::<4>().0) {
                    *to = [red, green, blue, 255];
                }
            }
            context.Unmap(&self.copy, 0);
        }
        Pixmap::from_vec(data, IntSize::from_wh(width, height)?)
    }
}

/// How long the picture of a film may stand still while its clock goes on, and how often to do
/// something about it before it's taken for how the film is.
const STUCK: Duration = Duration::from_millis(1200);
const MOST_PUSHES: u32 = 3;

/// What the thread of a player has. It hands over files, and takes the frames.
struct Projector {
    engine: mf::IMFMediaEngineEx,
    shared: Arc<Shared>,
    easel: Option<Easel>,
    /// The time of the last frame (in 100-ns Media Foundation ticks).
    last: i64,
    /// Minimum observed frame interval (in 100-ns ticks) for estimating drops.
    step: i64,
    /// Since when no new frame came, and where the film was then.
    waits: Option<(Instant, f64)>,
    /// How often the film was set going again since the last new frame.
    pushes: u32,
}

// SAFETY: Microsoft documents the media engine as free-threaded.
unsafe impl Send for Projector {}

impl Projector {
    fn run(mut self) {
        // SAFETY: this thread is new, so nothing else has decided this yet.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        loop {
            // SAFETY: plain questions.
            let playing =
                unsafe { !(self.engine.IsPaused().0 != 0 || self.engine.IsEnded().0 != 0) };
            let Some(next) = self.wait(playing) else {
                return;
            };
            if let Some(next) = next
                && self.play(next).is_err()
            {
                let broken = mf::MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED;
                // SAFETY: a plain call. The page hears about it as an error.
                let _ = unsafe { self.engine.SetErrorCode(broken) };
            }
            if self.rest_hidden() {
                continue;
            }
            if !self.look() {
                thread::sleep(BETWEEN_FRAMES);
            }
        }
    }

    /// Windows needs video ticks even when a player starts in the background.
    /// Skip the GPU transfer, pixel conversion and repaint until a tab or canvas
    /// needs the picture. The usual wait above still parks paused players.
    fn rest_hidden(&mut self) -> bool {
        if !self.shared.lock().rest_frame() {
            return false;
        }
        self.easel = None;
        self.last = -1;
        self.step = 0;
        self.waits = None;
        // SAFETY: a plain question on the projector thread.
        let _ = unsafe { self.engine.OnVideoStreamTick() };
        thread::sleep(Duration::from_millis(16));
        true
    }

    /// Waits until there may be something to do. Returns a new file, if there is one, or nothing
    /// if this is the end.
    fn wait(&self, playing: bool) -> Option<Option<Arc<Feed>>> {
        let mut state = self.shared.lock();
        let recent = state.until.is_some_and(|until| until > Instant::now());
        // A paused canvas can finish its last request as the linger period ends.
        let release = state.compact
            && state.frame.is_some()
            && state
                .canvas_until
                .is_none_or(|until| until <= Instant::now());
        if !(state.stopped || state.next.is_some() || playing || recent || release) {
            let waited = self.shared.news.wait(state);
            state = waited.expect("no panics while held");
        }
        if state.stopped {
            return None;
        }
        let next = state.next.take();
        if let Some(next) = &next
            && let Some(old) = state.now.replace(Arc::clone(next))
        {
            old.close();
        }
        Some(next)
    }

    fn play(&mut self, feed: Arc<Feed>) -> Result<()> {
        let kind = feed.kind.clone().unwrap_or_default();
        let name = format!("crust:media{}", ending_for(&kind));
        self.last = -1;
        self.step = 0;
        (self.waits, self.pushes) = (None, 0);
        self.shared.frames.store(0, Ordering::Relaxed);
        self.shared.dropped.store(0, Ordering::Relaxed);
        {
            let mut state = self.shared.lock();
            state.opened = state.turn;
        }
        // SAFETY: plain calls into Windows, with objects that live long enough.
        unsafe {
            let reel: IStream = Reel::new(feed).into();
            let stream = mf::MFCreateMFByteStreamOnStream(&reel)?;
            if let (false, Ok(about)) = (kind.is_empty(), stream.cast::<mf::IMFAttributes>()) {
                about.SetString(&mf::MF_BYTESTREAM_CONTENT_TYPE, &HSTRING::from(kind))?;
            }
            self.engine
                .SetSourceFromByteStream(&stream, &BSTR::from(name))
        }
    }

    /// Now and then Windows goes on with the sound and the clock of a film, but not with its
    /// picture. Going to where the film is gets that going again.
    fn push_if_stuck(&mut self) {
        // SAFETY: plain questions.
        let (rests, now) = unsafe {
            let rests = self.engine.IsPaused().as_bool() || self.engine.IsSeeking().as_bool();
            (rests, self.engine.GetCurrentTime())
        };
        // Films of one picture, or a few in a minute, have nothing to wait for.
        if rests || self.step == 0 {
            self.waits = None;
            return;
        }
        let (since, from) = *self.waits.get_or_insert((Instant::now(), now));
        let step = Duration::from_nanos(self.step.unsigned_abs() * 100);
        let patience = STUCK.max(step * 10) * (self.pushes + 1);
        let went = now - from;
        if since.elapsed() < patience || went < patience.as_secs_f64() / 2.0 {
            return;
        }
        self.waits = None;
        if self.pushes < MOST_PUSHES {
            self.pushes += 1;
            // SAFETY: a plain call. If it doesn't work, the film is no worse off.
            let _ = unsafe { self.engine.SetCurrentTime(now) };
        }
    }

    /// Takes the next frame, if there is one. Returns `true` when a new frame was painted.
    fn look(&mut self) -> bool {
        // SAFETY: a plain question.
        let time = unsafe { self.engine.OnVideoStreamTick() }.unwrap_or(-1);
        let Some((size, painter)) = size_of(&self.engine).zip(PAINTER.as_ref()) else {
            return false;
        };
        let (size, refresh) = {
            let state = self.shared.lock();
            let shown = state.shown.filter(|_| !state.whole);
            let size = shown.map_or(size, |shown| (shown.0.min(size.0), shown.1.min(size.1)));
            (size, state.refresh_frame)
        };
        let fits = self.easel.as_ref().is_some_and(|easel| easel.size == size);
        // A paused player may have no new tick on return, even after a hidden seek.
        if !refresh && (time < 0 || time == self.last && fits) {
            self.push_if_stuck();
            return false;
        }
        if !fits {
            self.easel = Easel::new(painter, size).ok();
        }
        let easel = self.easel.as_ref();
        if let Some(frame) = easel.and_then(|easel| easel.paint(painter, &self.engine)) {
            if self.last >= 0 && time > self.last {
                let dt = time - self.last;
                // Track nominal frame cadence (clamped >= 15 ms so container timestamp jitter
                // doesn't poison the cadence) and count genuinely skipped intervals.
                if (150_000..=5_000_000).contains(&dt) {
                    if self.step == 0 || dt < self.step {
                        self.step = dt;
                    } else if dt > self.step * 7 / 4 {
                        let missed = ((dt + self.step / 2) / self.step).saturating_sub(1) as u64;
                        self.shared.dropped.fetch_add(missed, Ordering::Relaxed);
                        self.shared.frames.fetch_add(missed, Ordering::Relaxed);
                    }
                }
            }
            self.shared.frames.fetch_add(1, Ordering::Relaxed);
            self.last = time;
            (self.waits, self.pushes) = (None, 0);
            {
                let mut state = self.shared.lock();
                state.frame = Some(Arc::new(Pixels(frame)));
                state.refresh_frame = false;
            }
            self.shared.news.notify_all();
            self.shared.redraw();
            return true;
        }
        false
    }
}

/// What files of a kind are usually called. Windows goes by this.
fn ending_for(kind: &str) -> &'static str {
    match kind.split(';').next().unwrap_or_default().trim() {
        "video/webm" | "audio/webm" => ".webm",
        "video/quicktime" => ".mov",
        "video/x-matroska" => ".mkv",
        "video/ogg" | "audio/ogg" | "application/ogg" => ".ogg",
        "audio/mpeg" | "audio/mp3" => ".mp3",
        "audio/mp4" | "audio/x-m4a" => ".m4a",
        "audio/aac" => ".aac",
        "audio/wav" | "audio/x-wav" | "audio/wave" => ".wav",
        "audio/flac" | "audio/x-flac" => ".flac",
        _ => ".mp4",
    }
}

// --- For `web/media.js` -------------------------------------------------------

#[derive(Trace, Finalize, JsData)]
struct Handle(#[unsafe_ignore_trace] Arc<Player>);

fn wrong(message: &'static str) -> JsError {
    JsNativeError::typ().with_message(message).into()
}

fn player(arguments: &[JsValue]) -> JsResult<Arc<Player>> {
    let object = arguments.get_or_undefined(0).as_object();
    let object = object.as_ref();
    let handle = object.and_then(|object| object.downcast_ref::<Handle>());
    let handle = handle.ok_or_else(|| wrong("Not a player"))?;
    Ok(Arc::clone(&handle.0))
}

fn number(arguments: &[JsValue], at: usize) -> u64 {
    arguments.get_or_undefined(at).as_number().unwrap_or(0.0) as u64
}

fn word(arguments: &[JsValue], at: usize, context: &mut Context) -> JsResult<String> {
    let text = arguments.get_or_undefined(at).to_string(context)?;
    Ok(text.to_std_string_lossy())
}

/// make(page, number, only sound, element): a player, or null if Windows has none.
fn make(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (page, id) = (number(arguments, 0), number(arguments, 1));
    let sound_only = arguments.get_or_undefined(2).to_boolean();
    let document = document_of(context).ok_or_else(|| wrong("No document"))?;
    let mut document = document.borrow_mut();
    let Some(postman) = rooms().get(&page).map(|room| room.postman.clone()) else {
        return Ok(JsValue::null());
    };
    let shell = Arc::clone(&document.shell_provider);
    let Ok(player) = Player::new(id, postman, sound_only, shell) else {
        return Ok(JsValue::null());
    };
    let player = Arc::new(player);
    if let Some(room) = rooms().get_mut(&page) {
        room.players.retain(|_, player| player.strong_count() > 0);
        room.players.insert(id, Arc::downgrade(&player));
    }
    if let (false, Some(node)) = (sound_only, node_of(arguments.get_or_undefined(3))) {
        let screen = Screen::new(Arc::downgrade(&player), document.font_context());
        document.set_custom_widget(node, Box::new(screen));
    }
    Ok(JsObject::from_proto_and_data(None, Handle(player)).into())
}

/// get(player, name): one of the things that elements know.
fn get(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let player = player(arguments)?;
    let engine = &player.engine;
    let name = word(arguments, 1, context)?;
    // SAFETY: plain questions.
    Ok(unsafe {
        match name.as_str() {
            "currentTime" => engine.GetCurrentTime().into(),
            "duration" => engine.GetDuration().into(),
            "paused" => engine.IsPaused().as_bool().into(),
            "ended" => engine.IsEnded().as_bool().into(),
            "seeking" => engine.IsSeeking().as_bool().into(),
            "readyState" => engine.GetReadyState().into(),
            "networkState" => engine.GetNetworkState().into(),
            "volume" => engine.GetVolume().into(),
            "muted" => engine.GetMuted().as_bool().into(),
            "playbackRate" => engine.GetPlaybackRate().into(),
            "defaultPlaybackRate" => engine.GetDefaultPlaybackRate().into(),
            "error" => {
                let error = engine.GetError();
                error.map_or(0, |error| error.GetErrorCode()).into()
            }
            "videoWidth" => player.size().0.into(),
            "videoHeight" => player.size().1.into(),
            "totalVideoFrames" => (player.shared.frames.load(Ordering::Relaxed) as f64).into(),
            "droppedVideoFrames" => (player.shared.dropped.load(Ordering::Relaxed) as f64).into(),
            _ => JsValue::undefined(),
        }
    })
}

/// set(player, name, value): whether that worked.
fn set(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let player = player(arguments)?;
    let engine = &player.engine;
    let name = word(arguments, 1, context)?;
    let value = arguments.get_or_undefined(2);
    let (number, yes) = (value.to_number(context)?, value.to_boolean());
    // SAFETY: plain calls.
    let done = unsafe {
        match name.as_str() {
            "currentTime" => engine.SetCurrentTime(number),
            "volume" => engine.SetVolume(number),
            "muted" => engine.SetMuted(yes),
            "playbackRate" => engine.SetPlaybackRate(number),
            "defaultPlaybackRate" => engine.SetDefaultPlaybackRate(number),
            "loop" => engine.SetLoop(yes),
            "autoplay" => engine.SetAutoPlay(yes),
            _ => Ok(()),
        }
    };
    Ok(done.is_ok().into())
}

/// act(player, what, address, turn): whether that worked.
fn act(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let player = player(arguments)?;
    // SAFETY: plain calls.
    let done = unsafe {
        match word(arguments, 1, context)?.as_str() {
            // It goes back to the usual speed on its own, which the rules don't allow.
            "play" => {
                let speed = player.engine.GetPlaybackRate();
                let done = player.engine.Play();
                if (player.engine.GetPlaybackRate() - speed).abs() > 0.001 {
                    let _ = player.engine.SetPlaybackRate(speed);
                }
                done
            }
            "pause" => player.engine.Pause(),
            "compact" => {
                let mut state = player.shared.lock();
                state.compact = arguments.get_or_undefined(2).to_boolean();
                for feed in state.next.iter().chain(state.now.iter()) {
                    feed.compact(state.compact);
                }
                state.until = Some(Instant::now() + LINGER);
                player.shared.news.notify_all();
                Ok(())
            }
            // The page wants none of this anymore.
            "leave" => {
                let feeds = {
                    let mut state = player.shared.lock();
                    state.address.clear();
                    state.clear_frame();
                    [state.next.take(), state.now.take()]
                };
                let done = player.engine.Pause();
                feeds.iter().flatten().for_each(|feed| feed.close());
                done
            }
            // From now on, only this file is the right one.
            "expect" => {
                let (address, turn) = (word(arguments, 2, context)?, number(arguments, 3));
                let mut state = player.shared.lock();
                state.address = address;
                state.turn = turn;
                state.clear_frame();
                state.in_pieces = false;
                Ok(())
            }
            _ => Ok(()),
        }
    };
    Ok(done.is_ok().into())
}

/// ranges(player, which): starts and ends, in seconds.
fn ranges(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let player = player(arguments)?;
    let which = word(arguments, 1, context)?;
    let mut all = Vec::new();
    // SAFETY: plain questions.
    unsafe {
        let found = match which.as_str() {
            "played" => player.engine.GetPlayed(),
            "seekable" => player.engine.GetSeekable(),
            _ => player.engine.GetBuffered(),
        };
        if let Ok(found) = found {
            for at in 0..found.GetLength() {
                let ends = [found.GetStart(at), found.GetEnd(at)];
                all.extend(ends.map(|end| end.unwrap_or_default()));
            }
        }
    }
    let (_, duration) = player.times();
    if which == "buffered" && duration.is_finite() && duration > 0.0 {
        // Windows doesn't know what has been loaded, only what it has read.
        let feed = player.shared.lock().now.clone();
        if let Some(feed) = feed {
            let second = |place: u64| place as f64 / feed.size.max(1) as f64 * duration;
            let parts = feed.parts().into_iter();
            all = parts
                .flat_map(|(from, to)| [second(from), second(to)])
                .collect();
        }
    }
    Ok(JsArray::from_iter(all.into_iter().map(JsValue::from), context).into())
}

/// For questions that aren't about a player on a page.
struct Nobody;

impl ShellProvider for Nobody {}

/// can(kind): whether Windows plays that, in the words of `canPlayType`.
fn can(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    thread_local! {
        static JUDGE: Option<Player> =
            Player::new(0, Postman::nobody(), false, Arc::new(Nobody)).ok();
    }
    let kind = word(arguments, 0, context)?;
    if kind.trim().is_empty() {
        // Windows crashes if it's asked about nothing.
        return Ok(js_string!("").into());
    }
    let kind = BSTR::from(kind);
    let answer = JUDGE.with(|judge| {
        // SAFETY: a plain question.
        unsafe { judge.as_ref()?.engine.CanPlayType(&kind).ok() }
    });
    Ok(match answer {
        Some(mf::MF_MEDIA_ENGINE_CANPLAY_PROBABLY) => js_string!("probably"),
        Some(mf::MF_MEDIA_ENGINE_CANPLAY_MAYBE) => js_string!("maybe"),
        _ => js_string!(""),
    }
    .into())
}

/// measure(player, element): makes the element as large as the video. Whether that changed.
fn measure(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let player = player(arguments)?;
    let size = size_of(&player.engine);
    let old = std::mem::replace(&mut player.shared.lock().size, size);
    if old != size
        && let Some(document) = document_of(context)
        && let Some(node) = node_of(arguments.get_or_undefined(1))
    {
        document.borrow_mut().resize_custom_widget(node);
    }
    Ok((old != size).into())
}

/// poster(player, picture): what to show before the first frame.
fn poster(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let player = player(arguments)?;
    let picture = picture_in(arguments.get_or_undefined(1));
    let pixels = picture.map(|picture| Arc::clone(&picture.pixels));
    player.shared.lock().poster = pixels;
    player.shared.redraw();
    Ok(JsValue::undefined())
}

/// frame(player, whether it asked for that): a picture of what it shows now, or null.
fn frame(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let player = player(arguments)?;
    let size = size_of(&player.engine);
    let mut state = player.shared.lock();
    let full = |state: &State| {
        let frame = state.frame.as_ref();
        !state.refresh_frame
            && frame.is_none_or(|frame| Some((frame.0.width(), frame.0.height())) == size)
    };
    state.canvas_until = Some(Instant::now() + LINGER);
    if state.compact {
        state.until = state.canvas_until;
    }
    if state.refresh_frame || (!state.whole && !full(&state)) {
        // Until now, frames were either hidden or only as large as the window.
        state.whole = true;
        state.until = Some(Instant::now() + LINGER);
        let news = &player.shared.news;
        news.notify_all();
        let waited = news.wait_timeout_while(state, FOR_A_FRAME, |state| !full(state));
        state = waited.expect("no panics while held").0;
    }
    state.whole = true;
    let pixels = state.frame.clone();
    let asked = arguments.get_or_undefined(1).to_boolean();
    let feed = state.now.as_ref();
    let clean = state.in_pieces || feed.is_some_and(|feed| feed.own || feed.open && asked);
    Ok(shown(
        pixels.map(|pixels| Rc::new(Picture { pixels, clean })),
    ))
}

/// Adds the functions for `web/media.js` to an object.
pub fn add_to(tools: &JsObject, context: &mut Context) -> JsResult<()> {
    let media = JsObject::with_null_proto();
    let all: [(&str, Work); 13] = [
        ("make", make),
        ("get", get),
        ("set", set),
        ("act", act),
        ("ranges", ranges),
        ("can", can),
        ("measure", measure),
        ("poster", poster),
        ("frame", frame),
        ("takes", source::takes),
        ("source", source::source),
        ("direct", source::direct),
        ("fill", source::fill),
    ];
    for (name, work) in all {
        let function = function(name, 0, work, context);
        media.set(JsString::from(name), function, true, context)?;
    }
    drm::add_to(&media, context)?;
    tools.set(js_string!("media"), media, true, context)?;
    Ok(())
}
