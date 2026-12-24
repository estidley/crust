//! `MediaSource`: pages hand over a video in pieces, and Windows puts them together.
//! `web/source.js` has the other half.

use super::{Player, maker, number, player, word, wrong};
use crate::bridge::Postman;
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsUint8Array};
use boa_engine::{Context, JsArgs, JsData, JsResult, JsValue};
use boa_gc::{Finalize, Trace};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{E_NOTIMPL, S_OK};
use windows::Win32::Media::MediaFoundation as mf;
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

    fn OnError(&self, _: HRESULT) {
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
    /// What Windows said before. It asks the graphics card each time, and `YouTube` asks 57 times.
    static KNOWN: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
    thread_local! {
        static JUDGE: Option<mf::IMFMediaSourceExtension> = new_source(Opened {
            player: 0,
            turn: 0,
            postman: Postman::nobody(),
        })
        .ok();
    }
    let kind = word(arguments, 0, context)?;
    if kind.trim().is_empty() {
        return Ok(false.into());
    }
    let kind = essence(&kind);
    let known = || KNOWN.lock().expect("no panics while held");
    if let Some(good) = known().get(&kind) {
        return Ok((*good).into());
    }
    let question = BSTR::from(&kind);
    let judge = |judge: &Option<mf::IMFMediaSourceExtension>| {
        // SAFETY: a plain question.
        judge
            .as_ref()
            .is_some_and(|judge| unsafe { judge.IsTypeSupported(&question).as_bool() })
    };
    let good = JUDGE.with(judge);
    known().insert(kind, good);
    Ok(good.into())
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
        state.frame = None;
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
