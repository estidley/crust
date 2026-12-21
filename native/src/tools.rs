//! Functions in Rust that the code in `web/` calls directly. Pages don't see them.

use crate::{canvas, crypto, database, dialogs, media, wasm};
use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer};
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
        ] {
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
