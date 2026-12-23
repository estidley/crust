//! Between Crust and scripts, bytes travel as text with one character each. These functions change
//! one into the other, a lot faster than a script could.

use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer, JsTypedArray, JsUint8Array};
use boa_engine::string::JsStrVariant;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsStr, JsString, JsValue};

type Tool = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

/// What `web/` calls these functions.
pub const TOOLS: [(&str, usize, Tool); 4] = [
    ("toBytes", 1, to_bytes),
    ("toLetters", 1, to_letters),
    ("encode", 1, encode),
    ("decode", 1, decode),
];

fn text(args: &[JsValue], context: &mut Context) -> JsResult<JsString> {
    args.get_or_undefined(0).to_string(context)
}

/// The bytes in a text with one character each.
fn bytes_of(letters: &JsString) -> Vec<u8> {
    match letters.as_str().variant() {
        JsStrVariant::Latin1(letters) => letters.to_vec(),
        JsStrVariant::Utf16(letters) => letters.iter().map(|letter| *letter as u8).collect(),
    }
}

fn is_ascii(text: &JsString) -> bool {
    match text.as_str().variant() {
        JsStrVariant::Latin1(text) => text.is_ascii(),
        JsStrVariant::Utf16(text) => text.iter().all(|unit| *unit < 0x80),
    }
}

/// `toBytes(letters)`: a `Uint8Array`.
fn to_bytes(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let letters = text(args, context)?;
    let block = match letters.as_str().variant() {
        JsStrVariant::Latin1(letters) => AlignedVec::from_slice(64, letters),
        JsStrVariant::Utf16(_) => AlignedVec::from_slice(64, &bytes_of(&letters)),
    };
    let buffer = JsArrayBuffer::from_byte_block(block, context)?;
    Ok(JsUint8Array::from_array_buffer(buffer, context)?.into())
}

/// `toLetters(bytes)`, where `bytes` is a view of an `ArrayBuffer`.
fn to_letters(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let wrong = || JsNativeError::typ().with_message("Not bytes");
    let view = args.get_or_undefined(0).as_object().ok_or_else(wrong)?;
    let view = JsTypedArray::from_object(view)?;
    let from = view.byte_offset(context)?;
    let length = view.byte_length(context)?;
    let whole = view.buffer(context)?.as_object().ok_or_else(wrong)?;
    let whole = JsArrayBuffer::from_object(whole)?;
    let bytes = whole.data();
    let bytes = bytes
        .as_deref()
        .and_then(|all| all.get(from..from + length));
    Ok(JsString::from(JsStr::latin1(bytes.unwrap_or_default())).into())
}

/// `encode(text)`: the UTF-8 for a text.
fn encode(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = text(args, context)?;
    if is_ascii(&text) {
        return Ok(text.into());
    }
    let utf8 = text.to_std_string_lossy();
    Ok(JsString::from(JsStr::latin1(utf8.as_bytes())).into())
}

/// `decode(letters)`: the text for UTF-8.
fn decode(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let letters = text(args, context)?;
    if is_ascii(&letters) {
        return Ok(letters.into());
    }
    let bytes = bytes_of(&letters);
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(JsString::from(text).into())
}
