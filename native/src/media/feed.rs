//! Hands Windows the data of a video or a sound while it's still being downloaded.

use crate::asks::lets_in;
use crate::net::{Failure, Net, origin_of};
use blitz_traits::net::Url;
use bytes::Bytes;
use reqwest::Response;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, S_OK, STG_E_INVALIDFUNCTION};
use windows::Win32::System::Com::{
    ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGTY_STREAM,
    STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows_core::{HRESULT, Ref, Result, implement};

const BLOCK: u64 = 256 << 10;
/// How much is loaded before it's needed.
const AHEAD: u64 = 16 << 20;
/// In a background tab, keep the current block and eight more.
const BACKGROUND_BLOCKS: u64 = 8;
/// It's quicker to wait for this much than to ask again.
const NEAR: u64 = 1 << 20;
/// How many blocks are kept.
const MOST_BLOCKS: usize = 128;
/// How often it's worth trying.
const MOST_FAILURES: u32 = 3;
/// The largest file that is kept as a whole, if its site can't send parts of it.
const MOST_WHOLE: usize = 512 << 20;

/// A file that is only partly here.
pub struct Feed {
    from: Option<Place>,
    pub size: u64,
    pub kind: Option<String>,
    /// It comes from the page's own site.
    pub own: bool,
    /// Its site lets scripts on this page read it.
    pub open: bool,
    state: Mutex<State>,
    news: Condvar,
}

struct Place {
    net: Arc<Net>,
    url: Url,
    page: Url,
}

#[derive(Default)]
struct State {
    blocks: BTreeMap<u64, Vec<u8>>,
    /// One active download can be waiting for room. Dropping the feed cancels it.
    room: Option<tokio::sync::oneshot::Sender<()>>,
    seekable: bool,
    compact: bool,
    /// The active download was ahead of the retained window. Restart on a miss.
    parked: bool,
    /// Where the download is.
    at: u64,
    /// What was read last.
    wanted: u64,
    /// The number of the download that counts.
    run: u64,
    closed: bool,
    failed: bool,
    /// How often it failed since something arrived.
    failures: u32,
}

impl State {
    fn wake_download(&mut self) {
        if let Some(sender) = self.room.take() {
            let _ = sender.send(());
        }
    }

    fn trim(&mut self) {
        let first = self.wanted / BLOCK;
        let last = first + BACKGROUND_BLOCKS;
        self.blocks
            .retain(|&number, _| (first..=last).contains(&number));
        if self.at > (last + 1) * BLOCK && !self.parked {
            self.run += 1;
            self.parked = true;
        }
    }
}

impl Feed {
    pub fn compact(&self, enabled: bool) {
        let mut state = self.lock();
        // A Content-Length alone doesn't mean discarded ranges can be fetched again.
        let compact = enabled && state.seekable;
        if state.compact != compact {
            state.compact = compact;
            state.wake_download();
        }
        if state.compact {
            state.trim();
        }
    }

    /// Starts loading, and returns once the site has answered.
    pub async fn open(
        net: Arc<Net>,
        url: Url,
        page: Url,
    ) -> std::result::Result<Arc<Self>, Failure> {
        let mut url = url;
        net.check(&mut url, &page, "media")?;
        if !matches!(url.scheme(), "http" | "https") {
            let request = blitz_traits::net::Request::get(url);
            let reply = net.part(request, Some(page), "media").await?;
            return Ok(Self::whole(&reply.body, reply.kind, true, true));
        }
        let mut reply = net.stream(&url, &page, 0).await?;
        let headers = reply.headers();
        let own = reply.url().origin() == page.origin();
        let open = lets_in(headers, &origin_of(&page));
        let kind = headers.get(CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok()).map(str::to_owned);
        let Some(size) = size_in(headers) else {
            let mut body = Vec::new();
            while let Some(chunk) = reply.chunk().await.map_err(Failure::other)? {
                body.extend_from_slice(&chunk);
                if body.len() > MOST_WHOLE {
                    return Err(Failure::other("that's too large"));
                }
            }
            return Ok(Self::whole(&body, kind, own, open));
        };
        let feed = Arc::new(Self {
            from: Some(Place { net, url, page }),
            size,
            kind,
            own,
            open,
            state: Mutex::new(State {
                seekable: reply.status().as_u16() == 206 && headers.contains_key(CONTENT_RANGE),
                ..State::default()
            }),
            news: Condvar::new(),
        });
        let weak = Arc::downgrade(&feed);
        feed.net()
            .start(async move { receive(weak, reply, 0).await });
        Ok(feed)
    }

    fn whole(body: &[u8], kind: Option<String>, own: bool, open: bool) -> Arc<Self> {
        let blocks = body.chunks(BLOCK as usize).map(<[u8]>::to_vec);
        let blocks = (0..).zip(blocks).collect();
        Arc::new(Self {
            from: None,
            size: body.len() as u64,
            kind,
            own,
            open,
            state: Mutex::new(State {
                blocks,
                ..State::default()
            }),
            news: Condvar::new(),
        })
    }

    fn net(&self) -> &Net {
        &self.from.as_ref().expect("this one loads").net
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no panics while held")
    }

    /// Nobody reads this any more.
    pub fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.wake_download();
        state.blocks.clear();
        self.news.notify_all();
    }

    /// Copies what's at a place, and waits for it if need be. Returns how much that was.
    fn read(self: &Arc<Self>, place: u64, into: &mut [u8]) -> std::result::Result<usize, ()> {
        if place >= self.size || into.is_empty() {
            return Ok(0);
        }
        let mut state = self.lock();
        let moved = state.wanted / BLOCK != place / BLOCK;
        if state.wanted != place {
            state.wanted = place;
            state.wake_download();
        }
        if moved && state.compact {
            state.trim();
        }
        loop {
            if state.closed {
                return Err(());
            }
            let here = state.blocks.get(&(place / BLOCK));
            if let Some(here) = here.and_then(|block| block.get((place % BLOCK) as usize..))
                && !here.is_empty()
            {
                let count = here.len().min(into.len());
                into[..count].copy_from_slice(&here[..count]);
                return Ok(count);
            }
            let Some(from) = &self.from else {
                return Err(());
            };
            if state.failures > MOST_FAILURES {
                return Err(());
            }
            let coming = (state.at..state.at + NEAR).contains(&place);
            if state.parked || state.failed || !coming {
                state.parked = false;
                let again = std::mem::take(&mut state.failed);
                state.run += 1;
                state.wake_download();
                state.at = place / BLOCK * BLOCK;
                let (weak, run, at) = (Arc::downgrade(self), state.run, state.at);
                let (net, url, page) = (Arc::clone(&from.net), from.url.clone(), from.page.clone());
                from.net.start(async move {
                    if again {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    match net.stream(&url, &page, at).await {
                        // Without this, it would be the start of the file again.
                        Ok(reply) if at == 0 || reply.status().as_u16() == 206 => {
                            receive(weak, reply, run).await;
                        }
                        _ => fail(&weak, run),
                    }
                });
            }
            let wait = Duration::from_secs(30);
            let (next, timeout) = self
                .news
                .wait_timeout(state, wait)
                .expect("no panics while held");
            state = next;
            if timeout.timed_out() {
                return Err(());
            }
        }
    }

    /// Which parts are here, as places in the file.
    pub fn parts(&self) -> Vec<(u64, u64)> {
        let mut parts: Vec<(u64, u64)> = Vec::new();
        for (&number, block) in &self.lock().blocks {
            let (from, to) = (number * BLOCK, number * BLOCK + block.len() as u64);
            match parts.last_mut() {
                Some(last) if last.1 == from => last.1 = to,
                _ => parts.push((from, to)),
            }
        }
        parts
    }
}

fn size_in(headers: &HeaderMap) -> Option<u64> {
    let text = |name| headers.get(name)?.to_str().ok();
    match text(CONTENT_RANGE) {
        Some(range) => range.rsplit('/').next()?.parse().ok(),
        None => text(CONTENT_LENGTH)?.parse().ok(),
    }
}

fn fail(feed: &Weak<Feed>, run: u64) {
    if let Some(feed) = feed.upgrade() {
        let mut state = feed.lock();
        if state.run == run {
            state.failed = true;
            state.failures += 1;
            feed.news.notify_all();
        }
    }
}

/// Keeps what a site sends.
async fn receive(feed: Weak<Feed>, mut reply: Response, run: u64) {
    loop {
        match reply.chunk().await {
            Ok(Some(chunk)) => {
                if !keep(&feed, run, chunk).await {
                    return;
                }
            }
            Ok(None) => return,
            Err(_) => return fail(&feed, run),
        }
    }
}

/// Returns whether to go on.
async fn keep(feed: &Weak<Feed>, run: u64, mut chunk: Bytes) -> bool {
    loop {
        let room = {
            let Some(feed) = feed.upgrade() else {
                return false;
            };
            let mut state = feed.lock();
            if state.run != run || state.closed {
                return false;
            }
            let ahead = if state.compact {
                BACKGROUND_BLOCKS * BLOCK
            } else {
                AHEAD
            };
            if state.at < state.wanted.saturating_add(ahead) {
                while !chunk.is_empty() {
                    let (number, offset) = (state.at / BLOCK, state.at % BLOCK);
                    let part = chunk.split_to(chunk.len().min((BLOCK - offset) as usize));
                    let block = state.blocks.entry(number).or_default();
                    block.truncate(offset as usize);
                    block.extend_from_slice(&part);
                    state.at += part.len() as u64;
                }
                if state.compact {
                    state.trim();
                }
                let wanted = state.wanted / BLOCK;
                while state.blocks.len() > MOST_BLOCKS {
                    let far = state.blocks.keys().copied();
                    let Some(far) = far.max_by_key(|number| number.abs_diff(wanted)) else {
                        break;
                    };
                    state.blocks.remove(&far);
                }
                state.failures = 0;
                feed.news.notify_all();
                return true;
            }
            // Register before unlocking so a read cannot race past the wait.
            let (sender, room) = tokio::sync::oneshot::channel();
            state.room = Some(sender);
            room
        };
        if room.await.is_err() {
            return false;
        }
    }
}

/// The file the way Windows reads it.
#[implement(IStream)]
pub struct Reel {
    feed: Arc<Feed>,
    at: AtomicU64,
}

impl Reel {
    pub fn new(feed: Arc<Feed>) -> Self {
        Self {
            feed,
            at: AtomicU64::new(0),
        }
    }
}

impl ISequentialStream_Impl for Reel_Impl {
    fn Read(&self, into: *mut c_void, count: u32, got: *mut u32) -> HRESULT {
        let into = if count == 0 {
            &mut []
        } else {
            // SAFETY: Windows hands over a place with room for this many bytes.
            unsafe { std::slice::from_raw_parts_mut(into.cast::<u8>(), count as usize) }
        };
        let mut sum = 0;
        while sum < into.len() {
            let place = self.at.load(Ordering::Relaxed);
            match self.feed.read(place, &mut into[sum..]) {
                Ok(0) => break,
                Ok(more) => {
                    sum += more;
                    self.at.fetch_add(more as u64, Ordering::Relaxed);
                }
                Err(()) => return E_FAIL,
            }
        }
        if !got.is_null() {
            // SAFETY: it points to a number, or to nothing.
            unsafe { got.write(sum as u32) };
        }
        S_OK
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
}

impl IStream_Impl for Reel_Impl {
    fn Seek(&self, by: i64, from: STREAM_SEEK, now: *mut u64) -> Result<()> {
        let start = match from {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => self.at.load(Ordering::Relaxed),
            STREAM_SEEK_END => self.feed.size,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let Some(at) = start.checked_add_signed(by) else {
            return Err(STG_E_INVALIDFUNCTION.into());
        };
        self.at.store(at, Ordering::Relaxed);
        if !now.is_null() {
            // SAFETY: it points to a number, or to nothing.
            unsafe { now.write(at) };
        }
        Ok(())
    }

    fn Stat(&self, stat: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        let all = STATSTG {
            r#type: STGTY_STREAM.0 as u32,
            cbSize: self.feed.size,
            ..STATSTG::default()
        };
        // SAFETY: Windows hands over a place for it.
        unsafe { stat.write(all) };
        Ok(())
    }

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_files_can_be_read_from_anywhere() {
        let body: Vec<u8> = (0..600_000_u32).map(|number| number as u8).collect();
        let feed = Feed::whole(&body, None, true, true);
        let reel: IStream = Reel::new(Arc::clone(&feed)).into();
        let mut into = [0; 1000];
        let mut got = 0;
        let place = BLOCK - 10;
        unsafe {
            reel.Seek(place as i64, STREAM_SEEK_SET, None)
                .expect("a place in the file");
            let done = reel.Read(into.as_mut_ptr().cast(), 1000, Some(&raw mut got));
            assert_eq!((done, got), (S_OK, 1000));
        }
        assert_eq!(into[..], body[place as usize..][..1000]);
        assert_eq!(feed.read(600_000, &mut into), Ok(0));
        assert_eq!(feed.parts(), [(0, 600_000)]);
        feed.close();
        assert!(feed.read(0, &mut into).is_err());
    }

    #[test]
    fn background_video_keeps_the_read_position_and_a_short_tail() {
        let feed = Feed::whole(&[7; 1024], None, true, true);
        feed.compact(true);
        assert!(!feed.lock().compact);
        {
            let mut state = feed.lock();
            state.seekable = true;
            state.blocks = (0..100).map(|n| (n, vec![n as u8])).collect();
            state.wanted = BLOCK * 19 + 10;
            state.at = BLOCK * 100;
        }
        feed.compact(true);
        {
            let mut state = feed.lock();
            assert_eq!(
                state.blocks.keys().copied().collect::<Vec<_>>(),
                (19..=27).collect::<Vec<_>>()
            );
            assert!(state.parked);
            assert_eq!(state.run, 1);
            state.wanted += BLOCK;
            state.trim();
            assert!(!state.blocks.contains_key(&19));
            assert_eq!(state.blocks[&20], [20]);
        }
        feed.compact(false);
        assert!(!feed.lock().compact);
        feed.close();
        assert!(feed.parts().is_empty());
    }

    #[tokio::test]
    async fn full_download_waits_for_reads_visibility_or_shutdown() {
        for action in ["read", "show", "hide", "close", "drop"] {
            let feed = Feed::whole(&[7; 1024], None, true, true);
            {
                let mut state = feed.lock();
                state.seekable = true;
                state.compact = action == "show";
                state.at = if state.compact {
                    BACKGROUND_BLOCKS * BLOCK
                } else {
                    AHEAD
                };
            }
            let weak = Arc::downgrade(&feed);
            let pending = keep(&weak, 0, Bytes::from_static(b"x"));
            tokio::pin!(pending);
            tokio::select! {
                biased;
                _ = &mut pending => panic!("full download did not wait"),
                _ = std::future::ready(()) => {}
            }
            assert!(feed.lock().room.is_some());
            match action {
                "read" => assert_eq!(feed.read(1, &mut [0]), Ok(1)),
                "show" => feed.compact(false),
                "hide" => feed.compact(true),
                "close" => feed.close(),
                _ => drop(feed),
            }
            let continued = tokio::time::timeout(Duration::from_secs(1), pending)
                .await
                .expect("download still waiting");
            assert_eq!(continued, matches!(action, "read" | "show"), "{action}");
        }
    }

    #[test]
    fn sizes_come_from_either_header() {
        let mut headers = HeaderMap::new();
        assert_eq!(size_in(&headers), None);
        headers.insert(CONTENT_LENGTH, "90".parse().expect("a number"));
        assert_eq!(size_in(&headers), Some(90));
        headers.insert(CONTENT_RANGE, "bytes 10-99/100".parse().expect("a range"));
        assert_eq!(size_in(&headers), Some(100));
    }
}
