//! Functions in Rust that the code in `web/` calls directly. Pages don't see them.

use crate::{bytes, canvas, crypto, database, dialogs, media, wasm};
use blitz_dom::Margin;
use blitz_vibey_script::{document_of, node_of};
use boa_engine::builtins::is_html_dda::IsHTMLDDA;
use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::property::Attribute;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue, NativeFunction, js_string};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

const MAX_STASHED_BUFFERS: usize = 4096;
const MAX_STASHED_BYTES: usize = 512 * 1024 * 1024;

/// Binary transfer side-table for zero-JSON `ArrayBuffer` transfer between
/// pages and Web Workers.
static STASHED_BUFFERS: LazyLock<Mutex<HashMap<u64, AlignedVec<u8>>>> =
    LazyLock::new(Mutex::default);
static STASHED_BYTES: AtomicUsize = AtomicUsize::new(0);
static NEXT_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

fn stash_buffer(_: &JsValue, args: &[JsValue], _context: &mut Context) -> JsResult<JsValue> {
    let obj = args
        .get_or_undefined(0)
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("expected ArrayBuffer"))?;
    let ab = JsArrayBuffer::from_object(obj)?;
    let byte_len = ab.data().as_deref().map_or(0, <[u8]>::len);
    let mut table = STASHED_BUFFERS.lock().expect("no panics while held");
    let current_bytes = STASHED_BYTES.load(Ordering::Relaxed);
    if table.len() >= MAX_STASHED_BUFFERS
        || current_bytes.saturating_add(byte_len) > MAX_STASHED_BYTES
    {
        return Err(JsNativeError::range()
            .with_message("transfer buffer quota exceeded")
            .into());
    }
    let detach = args.get_or_undefined(1).to_boolean();
    let block = if detach {
        ab.detach(&JsValue::undefined())?
    } else {
        let data = ab.data();
        AlignedVec::from_slice(64, data.as_deref().unwrap_or(&[]))
    };
    let stored_len = block.len();
    let id = NEXT_BUFFER_ID.fetch_add(1, Ordering::Relaxed);
    table.insert(id, block);
    STASHED_BYTES.fetch_add(stored_len, Ordering::Relaxed);
    Ok((id as f64).into())
}

fn take_buffer(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let id = args.get_or_undefined(0).to_number(context)? as u64;
    let block = match STASHED_BUFFERS
        .lock()
        .expect("no panics while held")
        .remove(&id)
    {
        Some(block) => {
            STASHED_BYTES.fetch_sub(block.len(), Ordering::Relaxed);
            block
        }
        None => AlignedVec::with_capacity(64, 0),
    };
    Ok(JsArrayBuffer::from_byte_block(block, context)?.into())
}

fn fill_random(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let obj = args
        .get_or_undefined(0)
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("expected ArrayBuffer"))?;
    let ab = JsArrayBuffer::from_object(obj)?;
    let offset = args.get_or_undefined(1).to_number(context)? as usize;
    let len = args.get_or_undefined(2).to_number(context)? as usize;
    let mut data = ab.data_mut();
    if let Some(slice) = data
        .as_deref_mut()
        .and_then(|d| d.get_mut(offset..offset + len))
    {
        getrandom::fill(slice).map_err(|_| JsNativeError::error().with_message("random failed"))?;
    }
    Ok(JsValue::undefined())
}

/// Says that a script observes sizes or positions, so the page hears when those may have changed.
fn observe_layout(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    if let Some(document) = document_of(context) {
        document.borrow_mut().layout_is_observed = true;
    }
    Ok(JsValue::undefined())
}

/// Lets promises go on now. Only for when no script of the page runs.
fn run_jobs(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    context.run_promise_jobs()?;
    Ok(JsValue::undefined())
}

/// `sighting(target, root, top, right, bottom, left, parts, whole)`: how much of the target shows
/// inside the root, from 0 to 1, or -1 if they don't touch. The bits of `parts` tell which margins
/// are parts of the root's size. With `whole`, gives the place and size of the target, of the
/// shared part and of the root instead.
fn sighting(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (Some(document), Some(target)) = (document_of(context), node_of(args.get_or_undefined(0)))
    else {
        return Ok(JsValue::undefined());
    };
    let parts = args.get_or_undefined(6).to_u32(context)?;
    let mut margins = [Margin::Pixels(0.0); 4];
    for (index, margin) in margins.iter_mut().enumerate() {
        let value = args.get_or_undefined(index + 2).to_number(context)?;
        *margin = if parts & (1 << index) == 0 {
            Margin::Pixels(value)
        } else {
            Margin::Part(value / 100.0)
        };
    }
    let sighting = {
        let mut document = document.borrow_mut();
        document.resolve_at_frame_time();
        document.sighting(target, node_of(args.get_or_undefined(1)), margins)
    };
    let Some(sighting) = sighting else {
        return Ok(JsValue::undefined());
    };
    if !args.get_or_undefined(7).to_boolean() {
        return Ok(JsValue::from(sighting.ratio().unwrap_or(-1.0)));
    }
    let numbers = [Some(sighting.target), sighting.seen, Some(sighting.root)]
        .into_iter()
        .flat_map(|rect| rect.map_or([0.0; 4], |rect| [rect.x, rect.y, rect.width, rect.height]))
        .map(JsValue::from);
    Ok(JsArray::from_iter(numbers, context).into())
}

/// The content box, the border box and the padding before the content of an element.
fn observed_size(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (Some(document), Some(target)) = (document_of(context), node_of(args.get_or_undefined(0)))
    else {
        return Ok(JsValue::undefined());
    };
    let size = {
        let mut document = document.borrow_mut();
        document.resolve_at_frame_time();
        document.observed_size(target)
    };
    Ok(JsArray::from_iter(size.map(JsValue::from), context).into())
}

/// Makes keyframes for `animate` known, and gives their name.
fn keyframes(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let frames = args.get_or_undefined(0).to_string(context)?;
    let Some(document) = document_of(context) else {
        return Ok(JsValue::undefined());
    };
    let name = document
        .borrow_mut()
        .script_keyframes(&frames.to_std_string_lossy());
    Ok(js_string!(name).into())
}

/// `animate(element, declarations)`: styles that go before those of the page, or none.
fn animate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let declarations = args.get_or_undefined(1);
    let declarations = if declarations.is_undefined() {
        None
    } else {
        Some(declarations.to_string(context)?.to_std_string_lossy())
    };
    if let (Some(document), Some(node)) = (document_of(context), node_of(args.get_or_undefined(0)))
    {
        document
            .borrow_mut()
            .set_script_animation(node, declarations.as_deref());
    }
    Ok(JsValue::undefined())
}

/// An object with the given prototype that claims not to exist: `typeof` says "undefined" and
/// `if` takes it for false. Only `document.all` is like that, so that scripts for very old
/// browsers don't take this one for theirs.
fn undetectable(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let proto = args.get_or_undefined(0).as_object();
    Ok(JsObject::from_proto_and_data(proto, IsHTMLDDA).into())
}

pub fn give_to_pages() {
    Context::extend_all(|context| {
        let tools = JsObject::with_null_proto();
        wasm::add_to(&tools, context)?;
        database::add_to(&tools, context)?;
        canvas::add_to(&tools, context)?;
        media::add_to(&tools, context)?;
        crypto::add_to(&tools, context)?;
        dialogs::add_to(&tools, context)?;

        for (name, len, func) in [
            (
                "stashBuffer",
                2usize,
                stash_buffer as fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
            ),
            ("takeBuffer", 1usize, take_buffer),
            ("fillRandom", 3usize, fill_random),
            ("observeLayout", 0usize, observe_layout),
            ("runJobs", 0usize, run_jobs),
            ("sighting", 8usize, sighting),
            ("observedSize", 1usize, observed_size),
            ("undetectable", 1usize, undetectable),
            ("keyframes", 1usize, keyframes),
            ("animate", 2usize, animate),
        ]
        .into_iter()
        .chain(bytes::TOOLS)
        {
            let built =
                FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(func))
                    .name(js_string!(name))
                    .length(len)
                    .build();
            tools.set(js_string!(name), built, false, context)?;
        }

        // `web/start.js` takes this away again before a page's own scripts run.
        let name = js_string!("__crust_tools");
        context.register_global_property(name, tools, Attribute::all())
    });
}
