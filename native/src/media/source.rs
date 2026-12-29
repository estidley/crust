//! `MediaSource`: pages hand over a video in pieces, and Windows puts them together.
//! `web/source.js` has the other half.

use super::{Player, maker, number, player, word, wrong};
use crate::bridge::Postman;
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsUint8Array};
use boa_engine::{Context, JsArgs, JsData, JsResult, JsValue};
use boa_gc::{Finalize, Trace};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex};
use windows::Win32::Foundation::{E_NOTIMPL, S_OK};
use windows::Win32::Media::MediaFoundation as mf;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows_core::{BOOL, BSTR, HRESULT, IUnknown, Interface, OutRef, Ref, Result, implement};

/// The address that stands for "ask me for the source".
const ADDRESS: &str = "crust-source:";

/// Something of Windows that may be used from any thread.
pub struct Anywhere<T>(pub T);

// SAFETY: only used for parts of the media engine, which Microsoft documents as free-threaded.
unsafe impl<T> Send for Anywhere<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Anywhere<T> {}

/// The source that a player gets next.
pub type Slot = Arc<Mutex<Option<Anywhere<mf::IMFMediaSourceExtension>>>>;

/// Hands a player its source.
#[implement(mf::IMFMediaEngineExtension)]
pub struct Desk(pub Slot);

impl mf::IMFMediaEngineExtension_Impl for Desk_Impl {
    fn CanPlayType(&self, _: BOOL, _: &BSTR) -> Result<mf::MF_MEDIA_ENGINE_CANPLAY> {
        Ok(mf::MF_MEDIA_ENGINE_CANPLAY_NOT_SUPPORTED)
    }

    fn BeginCreateObject(
        &self,
        address: &BSTR,
        _: Ref<mf::IMFByteStream>,
        kind: mf::MF_OBJECT_TYPE,
        _: OutRef<IUnknown>,
        callback: Ref<mf::IMFAsyncCallback>,
        state: Ref<IUnknown>,
    ) -> Result<()> {
        if kind != mf::MF_OBJECT_MEDIASOURCE || !address.to_string().starts_with(ADDRESS) {
            return Err(E_NOTIMPL.into());
        }
        // SAFETY: plain calls into Windows, with objects that live long enough.
        unsafe {
            let result = mf::MFCreateAsyncResult(None, callback.as_ref(), state.as_ref())?;
            result.SetStatus(S_OK)?;
            mf::MFInvokeCallback(&result)
        }
    }

    fn CancelObjectCreation(&self, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }

    fn EndCreateObject(&self, _: Ref<mf::IMFAsyncResult>) -> Result<IUnknown> {
        let source = self.0.lock().expect("no panics while held").take();
        source.ok_or_else(windows_core::Error::empty)?.0.cast()
    }
}

/// Hears what happens to a source.
#[implement(mf::IMFMediaSourceExtensionNotify)]
struct Opened {
    player: u64,
    /// The load that the page wants it for.
    turn: u64,
    postman: Postman,
}

impl Opened {
    fn say(&self, what: &str) {
        super::trace(self.player, format_args!("turn={} {what}", self.turn));
        let news = json!({ "media": self.player, "turn": self.turn, "source": what });
        self.postman.say(news);
    }
}

impl mf::IMFMediaSourceExtensionNotify_Impl for Opened_Impl {
    fn OnSourceOpen(&self) {
        self.say("sourceopen");
    }

    fn OnSourceEnded(&self) {
        self.say("sourceended");
    }

    fn OnSourceClose(&self) {
        self.say("sourceclose");
    }
}

/// Hears what happens to a buffer.
#[implement(mf::IMFSourceBufferNotify)]
struct Filled {
    player: u64,
    number: u64,
    postman: Postman,
}

impl Filled {
    fn say(&self, what: &str) {
        if matches!(what, "updateend" | "abort" | "error") {
            super::trace(self.player, format_args!("buffer={} {what}", self.number));
        }
        let news = json!({ "media": self.player, "buffer": self.number, "event": what });
        self.postman.say(news);
    }
}

impl mf::IMFSourceBufferNotify_Impl for Filled_Impl {
    fn OnUpdateStart(&self) {
        self.say("updatestart");
    }

    fn OnAbort(&self) {
        self.say("abort");
    }

    fn OnError(&self, code: HRESULT) {
        super::trace(self.player, format_args!("buffer={} {code:?}", self.number));
        self.say("error");
    }

    fn OnUpdate(&self) {
        self.say("update");
    }

    fn OnUpdateEnd(&self) {
        self.say("updateend");
    }
}

// --- For `web/source.js` ------------------------------------------------------

#[derive(Trace, Finalize, JsData)]
struct Source {
    #[unsafe_ignore_trace]
    inner: mf::IMFMediaSourceExtension,
    #[unsafe_ignore_trace]
    postman: Postman,
    player: u64,
}

#[derive(Trace, Finalize, JsData)]
struct Buffer(#[unsafe_ignore_trace] mf::IMFSourceBuffer);

fn new_source(ear: Opened) -> Result<mf::IMFMediaSourceExtension> {
    let ear: mf::IMFMediaSourceExtensionNotify = ear.into();
    // SAFETY: plain calls into Windows, with objects that live long enough.
    unsafe {
        let maker: mf::IMFMediaEngineClassFactoryEx = maker()?.cast()?;
        let mut wishes = None;
        mf::MFCreateAttributes(&raw mut wishes, 2)?;
        let wishes = wishes.ok_or_else(windows_core::Error::empty)?;
        if let Some(painter) = &*super::PAINTER {
            wishes.SetUnknown(&mf::MF_MEDIA_ENGINE_DXGI_MANAGER, &painter.manager)?;
        }
        wishes.SetUnknown(&mf::MF_MSE_CALLBACK, &ear)?;
        maker.CreateMediaSourceExtension(0, &wishes)
    }
}

/// takes(kind): whether pages may hand over pieces of this kind.
pub fn takes(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let kind = word(arguments, 0, context)?;
    Ok((!kind.trim().is_empty() && plays(essence(&kind))).into())
}

/// Whether Windows can play pieces of the kind with this `essence`.
///
/// The first question about each codec takes 50 ms, because Windows asks the graphics card.
fn plays(kind: String) -> bool {
    /// What Windows said before, or `None` while it's being asked.
    static KNOWN: Mutex<BTreeMap<String, Option<bool>>> = Mutex::new(BTreeMap::new());
    static ANSWERED: Condvar = Condvar::new();
    thread_local! {
        static JUDGE: Option<mf::IMFMediaSourceExtension> = new_source(Opened {
            player: 0,
            turn: 0,
            postman: Postman::nobody(),
        })
        .ok();
    }
    let mut known = KNOWN.lock().expect("no panics while held");
    loop {
        match known.get(&kind) {
            Some(Some(good)) => return *good,
            Some(None) => known = ANSWERED.wait(known).expect("no panics while held"),
            None => break,
        }
    }
    known.insert(kind.clone(), None);
    drop(known);

    let question = BSTR::from(&kind);
    let judge = |judge: &Option<mf::IMFMediaSourceExtension>| {
        // SAFETY: a plain question.
        judge
            .as_ref()
            .is_some_and(|judge| unsafe { judge.IsTypeSupported(&question).as_bool() })
    };
    let good = JUDGE.with(judge);
    let mut known = KNOWN.lock().expect("no panics while held");
    known.insert(kind, Some(good));
    ANSWERED.notify_all();
    good
}

/// Asks Windows about the kinds of video that a script names, if it's one that will ask. A script
/// takes a while to be read, so the answers often are there when it wants them.
pub fn look_ahead(script: &str) {
    if !script.contains("isTypeSupported") {
        return;
    }
    let kinds = kinds_in(script);
    if !kinds.is_empty() {
        let thread = std::thread::Builder::new().name("ask what plays".into());
        let ask = move || {
            // SAFETY: once per thread, before anything that needs it.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            for kind in kinds {
                plays(kind);
            }
        };
        // Without it, the page asks and waits.
        let _ = thread.spawn(ask);
    }
}

/// The kinds of video and sound with codecs that stand in a script, such as
/// `video/mp4; codecs="avc1.42001E"`.
fn kinds_in(script: &str) -> BTreeSet<String> {
    /// More than any script needs.
    const MOST: usize = 40;
    const NEAR: usize = 60;
    let kind = |(at, codecs): (usize, &str)| {
        let before = &script[script.floor_char_boundary(at.saturating_sub(NEAR))..at];
        let start = before.rfind("video/").max(before.rfind("audio/"))?;
        let container = before[start..].strip_suffix("; ")?;
        let rest = &script[at + codecs.len()..];
        let rest = rest[..rest.floor_char_boundary(NEAR)].trim_start_matches('\\');
        let (codecs, _) = rest.strip_prefix('"')?.split_once(['"', '\\'])?;
        let is_plain = |text: &str, more: &str| {
            let good = |letter: char| letter.is_ascii_alphanumeric() || more.contains(letter);
            !text.is_empty() && text.chars().all(good)
        };
        (is_plain(container, "/-") && is_plain(codecs, ".,- "))
            .then(|| essence(&format!("{container}; codecs=\"{codecs}\"")))
    };
    let mut kinds = BTreeSet::new();
    for found in script.match_indices("codecs=") {
        kinds.extend(kind(found));
        if kinds.len() == MOST {
            break;
        }
    }
    kinds
}

/// The parts of a kind that decide whether it can play. Browsers ignore parameters they don't
/// know, such as `width`. `eotf` is one of those: a browser that knows it counts as a television
/// that shows HDR.
fn essence(kind: &str) -> String {
    let mut parts = pieces(kind);
    let mut essence = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
    for part in parts {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"');
        if name == "codecs" {
            essence += &format!("; {name}=\"{value}\"");
        }
    }
    essence
}

/// Splits at the semicolons that aren't in quotes.
fn pieces(kind: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    kind.split(move |letter| {
        quoted ^= letter == '"';
        letter == ';' && !quoted
    })
}

/// source(player): makes a source and gives it to the player. Null if that didn't work.
pub fn source(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let player: Arc<Player> = player(arguments)?;
    let ear = Opened {
        player: player.number,
        turn: player.shared.lock().turn,
        postman: player.postman.clone(),
    };
    let Ok(source) = new_source(ear) else {
        return Ok(JsValue::null());
    };
    *player.slot.lock().expect("no panics while held") = Some(Anywhere(source.clone()));
    {
        let mut state = player.shared.lock();
        for old in [state.next.take(), state.now.take()].into_iter().flatten() {
            old.close();
        }
        state.in_pieces = true;
        state.clear_frame();
        state.opened = state.turn;
    }
    // SAFETY: a plain call.
    if unsafe { player.engine.SetSource(&BSTR::from(ADDRESS)) }.is_err() {
        return Ok(JsValue::null());
    }
    let handle = Source {
        inner: source,
        postman: player.postman.clone(),
        player: player.number,
    };
    Ok(JsObject::from_proto_and_data(None, handle).into())
}

/// direct(source, what, value, number): changes a source, or tells something about it.
pub fn direct(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let what = word(arguments, 1, context)?;
    let kind = (what == "add")
        .then(|| word(arguments, 2, context))
        .transpose()?;
    let object = arguments.get_or_undefined(0).as_object();
    let source = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Source>());
    let source = source.ok_or_else(|| wrong("Not a source"))?;
    let value = arguments.get_or_undefined(2);
    // SAFETY: plain calls.
    let done = unsafe {
        match what.as_str() {
            "duration" => return Ok(source.inner.GetDuration().into()),
            "lasts" => source
                .inner
                .SetDuration(value.as_number().unwrap_or(f64::NAN)),
            "end" => source.inner.SetEndOfStream(match number(arguments, 2) {
                1 => mf::MF_MSE_ERROR_NETWORK,
                2 => mf::MF_MSE_ERROR_DECODE,
                _ => mf::MF_MSE_ERROR_NOERROR,
            }),
            "drop" => {
                let buffer = value.as_object();
                let buffer = buffer
                    .as_ref()
                    .and_then(|buffer| buffer.downcast_ref::<Buffer>());
                let buffer = buffer.ok_or_else(|| wrong("Not a buffer"))?;
                source.inner.RemoveSourceBuffer(&buffer.0)
            }
            "add" => {
                let ear = Filled {
                    player: source.player,
                    number: number(arguments, 3),
                    postman: source.postman.clone(),
                };
                let ear: mf::IMFSourceBufferNotify = ear.into();
                let kind = BSTR::from(kind.unwrap_or_default());
                return Ok(match source.inner.AddSourceBuffer(&kind, &ear) {
                    Ok(buffer) => JsObject::from_proto_and_data(None, Buffer(buffer)).into(),
                    Err(_) => JsValue::null(),
                });
            }
            _ => Ok(()),
        }
    };
    Ok(done.is_ok().into())
}

/// fill(buffer, what, value, end): changes a buffer, or tells something about it. Null if it has
/// to finish something else first.
pub fn fill(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let what = word(arguments, 1, context)?;
    let object = arguments.get_or_undefined(0).as_object();
    let buffer = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Buffer>());
    let buffer = &buffer.ok_or_else(|| wrong("Not a buffer"))?.0;
    let float = |at| arguments.get_or_undefined(at).as_number().unwrap_or(0.0);
    // SAFETY: a plain question.
    let busy = unsafe { buffer.GetUpdating().as_bool() };
    match what.as_str() {
        "busy" => return Ok(busy.into()),
        "abort" | "buffered" => {}
        _ if busy => return Ok(JsValue::null()),
        _ => {}
    }
    // SAFETY: plain calls. The bytes stay where they are until the call returns.
    let done = unsafe {
        match what.as_str() {
            "append" => {
                let piece = arguments.get_or_undefined(2).as_object();
                let piece = JsUint8Array::from_object(piece.ok_or_else(|| wrong("Not bytes"))?)?;
                let (from, long) = (piece.byte_offset(context)?, piece.byte_length(context)?);
                let whole = piece.buffer(context)?.as_object();
                let whole = JsArrayBuffer::from_object(whole.ok_or_else(|| wrong("Not bytes"))?)?;
                let whole = whole.data().ok_or_else(|| wrong("The bytes are gone"))?;
                buffer.Append(&whole[from..from + long])
            }
            "abort" => buffer.Abort(),
            "remove" => buffer.Remove(float(2), float(3)),
            "offset" => buffer.SetTimeStampOffset(float(2)),
            "from" => buffer.SetAppendWindowStart(float(2)),
            "until" => buffer.SetAppendWindowEnd(float(2)),
            "mode" => {
                let in_a_row = arguments.get_or_undefined(2).to_boolean();
                let mode = if in_a_row {
                    mf::MF_MSE_APPEND_MODE_SEQUENCE
                } else {
                    mf::MF_MSE_APPEND_MODE_SEGMENTS
                };
                let modes = buffer.cast::<mf::IMFSourceBufferAppendMode>();
                modes.and_then(|modes| modes.SetAppendMode(mode))
            }
            "buffered" => {
                let mut all = Vec::new();
                if let Ok(found) = buffer.GetBuffered() {
                    for at in 0..found.GetLength() {
                        let ends = [found.GetStart(at), found.GetEnd(at)];
                        all.extend(ends.map(|end| JsValue::from(end.unwrap_or_default())));
                    }
                }
                return Ok(JsArray::from_iter(all, context).into());
            }
            _ => Ok(()),
        }
    };
    Ok(done.is_ok().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_name_the_kinds_they_will_ask_about() {
        let script = r#"
            const ask = (kind) => MediaSource.isTypeSupported(kind);
            ask('video/webm; codecs="vp9"'); ask('video/webm; codecs="vp9"; width=3840');
            ask("audio/mp4; codecs=\"mp4a.40.2\""); ask('video/mp4; codecs="avc1.42001E, mp4a.40.2"');
            ask(`video/mp4; codecs="${codec}"`); ask('video/mp4; codecs=' + codec);
            ask("ééééééééééééééééééééééééééééééééé codecs="); ask('codecs="vp9"');
        "#;
        let kinds: Vec<_> = kinds_in(script).into_iter().collect();
        let expected = [
            r#"audio/mp4; codecs="mp4a.40.2""#,
            r#"video/mp4; codecs="avc1.42001E, mp4a.40.2""#,
            r#"video/webm; codecs="vp9""#,
        ];
        assert_eq!(kinds, expected);
    }
}
