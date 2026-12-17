//! The functions of WebGL that scripts call. `web/webgl.js` has the rest.
//!
//! Calls go to the graphics driver as they are, after checks that they can't
//! make it read or write memory that isn't the page's.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;

use boa_engine::builtins::typed_array::TypedArrayKind;
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsTypedArray};
use boa_engine::{
    Context, Finalize, JsArgs, JsData, JsResult, JsString, JsValue, Trace, js_string,
};
use boa_gc::GcRefCell;
use glow::HasContext;

use super::driver::{Driver, Holds, Masks, Wishes};
use super::{Canvas, NOTHING, Work, buffer, source, wrong};

const MOST_ATTRIBUTES: usize = 32;
const FLIP: u32 = 0x9240;
const PREMULTIPLY: u32 = 0x9241;

/// Where the vertices of a vertex array object come from.
#[derive(Clone, Copy, Default)]
struct Arrays {
    enabled: u32,
    sources: [u32; MOST_ATTRIBUTES],
    offsets: [i32; MOST_ATTRIBUTES],
    elements: u32,
}

pub struct Surface {
    driver: Driver,
    second: bool,
    keep: bool,
    /// Something was drawn that the page doesn't show yet.
    drawn: Cell<bool>,
    /// The page showed the last frame, so the next one starts empty.
    showed: Cell<bool>,
    error: Cell<u32>,
    arrays: RefCell<HashMap<u32, Arrays>>,
    array_object: Cell<u32>,
    array_buffer: Cell<u32>,
    unpack_buffer: Cell<u32>,
    pack_buffer: Cell<u32>,
    flip: Cell<bool>,
    premultiply: Cell<bool>,
    masks: Cell<Masks>,
    /// The program in use.
    program: Cell<u32>,
    /// How often each program was linked.
    links: RefCell<HashMap<u32, u32>>,
}

/// A context as scripts have it.
#[derive(Trace, Finalize, JsData)]
struct Drawing {
    #[unsafe_ignore_trace]
    surface: Rc<Surface>,
    canvas: JsObject,
    /// The prototypes of buffers, textures and so on.
    kinds: JsObject,
    things: GcRefCell<HashMap<(u32, u32), JsObject>>,
}

/// A buffer, a texture, or something else that belongs to a context.
#[derive(Trace, Finalize, JsData)]
struct Thing {
    #[unsafe_ignore_trace]
    owner: Rc<Surface>,
    #[unsafe_ignore_trace]
    kind: u32,
    #[unsafe_ignore_trace]
    name: Cell<Option<NonZeroU32>>,
    /// Buffers, textures and the like only count as such once they were bound.
    #[unsafe_ignore_trace]
    used: Cell<bool>,
}

#[derive(Trace, Finalize, JsData)]
struct Place {
    #[unsafe_ignore_trace]
    owner: Rc<Surface>,
    #[unsafe_ignore_trace]
    place: glow::UniformLocation,
    /// The program, and how often it was linked: places are only good for that link.
    #[unsafe_ignore_trace]
    program: (u32, u32),
}

const BUFFER: u32 = 0;
const TEXTURE: u32 = 1;
const FRAME: u32 = 2;
const RENDER: u32 = 3;
const PROGRAM: u32 = 4;
const SHADER: u32 = 5;
const VERTICES: u32 = 6;
const SAMPLER: u32 = 7;
const QUERY: u32 = 8;
const FEEDBACK: u32 = 9;

impl Surface {
    fn gl(&self) -> &glow::Context {
        self.driver.choose();
        &self.driver.gl
    }

    /// Keeps the first error until a script asks for it.
    fn fail(&self, error: u32) {
        if self.error.get() == glow::NO_ERROR {
            self.error.set(error);
        }
    }

    /// Keeps the driver's error, before a call that would lose it.
    fn keep_errors(&self) {
        // SAFETY: this only asks.
        let error = unsafe { self.gl().get_error() };
        if error != glow::NO_ERROR {
            self.fail(error);
        }
    }

    fn link_of(&self, program: u32) -> u32 {
        self.links.borrow().get(&program).copied().unwrap_or(0)
    }

    fn vertices(&self, change: impl FnOnce(&mut Arrays)) {
        change(
            self.arrays
                .borrow_mut()
                .entry(self.array_object.get())
                .or_default(),
        );
    }

    /// Readies the picture for drawing. Pages expect it to be empty in each frame.
    fn begin(&self) {
        if self.showed.replace(false) && !self.keep {
            self.driver.wipe(self.masks.get());
        }
    }

    /// Whether everything that a draw call reads is in a buffer.
    fn can_draw(&self, with_elements: bool) -> bool {
        let arrays = self.arrays.borrow();
        let good = match arrays.get(&self.array_object.get()) {
            Some(own) => {
                let given = (0..MOST_ATTRIBUTES)
                    .take_while(|at| own.enabled >> at != 0)
                    .all(|at| own.enabled & 1 << at == 0 || own.sources[at] != 0);
                given && (!with_elements || own.elements != 0)
            }
            None => !with_elements,
        };
        if !good {
            self.fail(glow::INVALID_OPERATION);
        }
        good
    }

    /// The new picture, if there is one. `shows` says whether the window shows it.
    pub fn news(&self, shows: bool) -> Option<(Vec<u8>, u32, u32)> {
        if shows {
            self.showed.set(true);
        }
        if !self.drawn.replace(false) {
            return None;
        }
        let (width, height) = self.driver.size();
        Some((self.driver.pixels(), width, height))
    }
}

// --- What scripts hand over ---------------------------------------------------

fn drawing<R>(this: &JsValue, work: impl FnOnce(&Drawing) -> R) -> JsResult<R> {
    let object = this.as_object();
    let found = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Drawing>());
    found
        .map(|found| work(&found))
        .ok_or_else(|| wrong("Illegal invocation"))
}

fn surface(this: &JsValue) -> JsResult<Rc<Surface>> {
    drawing(this, |drawing| Rc::clone(&drawing.surface))
}

/// Notes that the picture changed, and has the page show it.
fn changed(this: &JsValue, surface: &Surface) -> JsResult<()> {
    if surface.drawn.replace(true) {
        return Ok(());
    }
    drawing(this, |drawing| {
        if let Some(canvas) = drawing.canvas.downcast_ref::<Canvas>() {
            canvas.sheet.borrow_mut().touch();
        }
    })
}

fn u(given: &[JsValue], at: usize, context: &mut Context) -> JsResult<u32> {
    given.get_or_undefined(at).to_u32(context)
}

fn i(given: &[JsValue], at: usize, context: &mut Context) -> JsResult<i32> {
    given.get_or_undefined(at).to_i32(context)
}

fn f(given: &[JsValue], at: usize, context: &mut Context) -> JsResult<f32> {
    Ok(given.get_or_undefined(at).to_number(context)? as f32)
}

fn b(given: &[JsValue], at: usize, _: &mut Context) -> JsResult<bool> {
    Ok(given.get_or_undefined(at).to_boolean())
}

fn text(given: &[JsValue], at: usize, context: &mut Context) -> JsResult<String> {
    Ok(given
        .get_or_undefined(at)
        .to_string(context)?
        .to_std_string_lossy())
}

/// The name that the driver has for a thing. `null` is no thing. Things of other
/// contexts are refused.
fn name(surface: &Rc<Surface>, value: &JsValue, kind: u32) -> Result<Option<NonZeroU32>, ()> {
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    let object = value.as_object();
    let thing = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Thing>());
    match thing {
        Some(thing)
            if thing.kind == kind
                && Rc::ptr_eq(&thing.owner, surface)
                && thing.name.get().is_some() =>
        {
            Ok(thing.name.get())
        }
        _ => {
            surface.fail(glow::INVALID_OPERATION);
            Err(())
        }
    }
}

/// The bytes of a buffer, or of the part of it that a typed array shows.
fn bytes(value: &JsValue, context: &mut Context) -> JsResult<Option<Vec<u8>>> {
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    if let Ok(array) = JsTypedArray::from_object(object.clone()) {
        if let Some(bytes) = array.with_bytes(<[u8]>::to_vec) {
            return Ok(Some(bytes));
        }
        let (start, length) = (array.byte_offset(context)?, array.byte_length(context)?);
        let whole = array.buffer(context)?.as_object();
        let whole = JsArrayBuffer::from_object(whole.ok_or_else(|| wrong("No bytes"))?)?;
        let data = whole.data();
        let part = data
            .as_ref()
            .and_then(|data| data.get(start..start + length));
        return Ok(part.map(<[u8]>::to_vec));
    }
    let buffer = JsArrayBuffer::from_object(object)?;
    let data = buffer.data().map(|data| data.to_vec());
    Ok(data)
}

/// Where the part of a typed array is that a script wants: from, to, and the size of
/// one number. `at` is where the script says how many numbers to skip and to take.
fn part_of(
    value: &JsValue,
    length: usize,
    given: &[JsValue],
    at: usize,
    context: &mut Context,
) -> JsResult<Option<(usize, usize, usize)>> {
    let one = match value.as_object().map(JsTypedArray::from_object) {
        Some(Ok(array)) => array.byte_length(context)? / array.length(context)?.max(1),
        _ => 1,
    };
    let count = length / one.max(1);
    let skip = given.get_or_undefined(at).to_length(context)? as usize;
    let take = given.get_or_undefined(at + 1).to_length(context)? as usize;
    let end = if take == 0 {
        Some(count)
    } else {
        skip.checked_add(take)
    };
    let found = end.filter(|end| skip <= *end && *end <= count);
    Ok(found.map(|end| (skip, end, one)))
}

/// The bytes that a script wants to send, of which it can leave out some.
fn bytes_part(
    given: &[JsValue],
    at: usize,
    part: usize,
    context: &mut Context,
) -> JsResult<Option<Vec<u8>>> {
    let value = given.get_or_undefined(at);
    let Some(mut data) = bytes(value, context)? else {
        return Ok(None);
    };
    if given.len() > part {
        let Some((from, to, one)) = part_of(value, data.len(), given, part, context)? else {
            return Ok(None);
        };
        data.truncate(to * one);
        data.drain(..from * one);
    }
    Ok(Some(data))
}

/// The numbers of a list, or of a typed array.
fn list<T>(
    value: &JsValue,
    context: &mut Context,
    read: fn(&JsValue, &mut Context) -> JsResult<T>,
) -> JsResult<Vec<T>> {
    let object = value.as_object().ok_or_else(|| wrong("This is no list"))?;
    let length = object
        .get(js_string!("length"), context)?
        .to_length(context)?;
    (0..length.min(1 << 20))
        .map(|at| {
            object
                .get(at as u32, context)
                .and_then(|value| read(&value, context))
        })
        .collect()
}

fn floats(value: &JsValue, context: &mut Context) -> JsResult<Vec<f32>> {
    let array = value
        .as_object()
        .and_then(|object| JsTypedArray::from_object(object).ok())
        .filter(|array| array.kind() == Some(TypedArrayKind::Float32));
    let numbers = array.and_then(|array| {
        array.with_bytes(|bytes| {
            let (parts, _) = bytes.as_chunks::<4>();
            parts.iter().map(|part| f32::from_le_bytes(*part)).collect()
        })
    });
    if let Some(numbers) = numbers {
        return Ok(numbers);
    }
    list(value, context, |value, context| {
        Ok(value.to_number(context)? as f32)
    })
}

/// Leaves the numbers that a script wants to send. Nothing is left if there aren't as
/// many.
fn numbers_part<T>(
    mut values: Vec<T>,
    given: &[JsValue],
    part: usize,
    context: &mut Context,
) -> JsResult<Vec<T>> {
    if given.len() > part {
        let found = part_of(&JsValue::undefined(), values.len(), given, part, context)?;
        let (from, to, _) = found.unwrap_or_default();
        values.truncate(to);
        values.drain(..from);
    }
    Ok(values)
}

/// How many bytes a pixel has. Nothing for what there is not.
fn pixel_size(format: u32, kind: u32) -> Option<usize> {
    let parts = match format {
        glow::RED | glow::RED_INTEGER | glow::ALPHA | glow::LUMINANCE | glow::DEPTH_COMPONENT => 1,
        glow::RG | glow::RG_INTEGER | glow::LUMINANCE_ALPHA => 2,
        glow::RGB | glow::RGB_INTEGER => 3,
        glow::RGBA | glow::RGBA_INTEGER => 4,
        glow::DEPTH_STENCIL => 1,
        _ => return None,
    };
    Some(match kind {
        glow::UNSIGNED_BYTE | glow::BYTE => parts,
        glow::UNSIGNED_SHORT | glow::SHORT | glow::HALF_FLOAT | 0x8D61 => parts * 2,
        glow::UNSIGNED_INT | glow::INT | glow::FLOAT => parts * 4,
        glow::UNSIGNED_SHORT_5_6_5
        | glow::UNSIGNED_SHORT_4_4_4_4
        | glow::UNSIGNED_SHORT_5_5_5_1 => 2,
        glow::UNSIGNED_INT_2_10_10_10_REV
        | glow::UNSIGNED_INT_10F_11F_11F_REV
        | glow::UNSIGNED_INT_5_9_9_9_REV
        | glow::UNSIGNED_INT_24_8 => 4,
        glow::FLOAT_32_UNSIGNED_INT_24_8_REV => 8,
        _ => return None,
    })
}

/// Where the pixels of a picture are in what a script hands over.
struct Layout {
    /// How many bytes the driver reads or writes.
    needed: usize,
    /// Where the first row starts.
    start: usize,
    /// How far it is from one row to the next.
    row: usize,
}

/// Works out how the driver reads or writes a picture, with its current way of laying
/// out rows.
fn layout(gl: &glow::Context, packs: bool, size: [i32; 3], pixel: usize) -> Option<Layout> {
    let names = match packs {
        true => [
            glow::PACK_ALIGNMENT,
            glow::PACK_ROW_LENGTH,
            glow::PACK_SKIP_PIXELS,
            glow::PACK_SKIP_ROWS,
        ],
        false => [
            glow::UNPACK_ALIGNMENT,
            glow::UNPACK_ROW_LENGTH,
            glow::UNPACK_SKIP_PIXELS,
            glow::UNPACK_SKIP_ROWS,
        ],
    };
    // SAFETY: these only ask for numbers.
    let ask = |name| unsafe { usize::try_from(gl.get_parameter_i32(name)).ok() };
    let [align, row_length, skip_pixels, skip_rows] = names.map(ask);
    let (image_height, skip_images) = match packs || size[2] == 1 {
        true => (0, 0),
        false => (
            ask(glow::UNPACK_IMAGE_HEIGHT)?,
            ask(glow::UNPACK_SKIP_IMAGES)?,
        ),
    };
    let [width, height, depth] = size.map(|length| usize::try_from(length).ok());
    let (width, height, depth) = (width?, height?, depth?);
    if width == 0 || height == 0 || depth == 0 {
        return Some(Layout {
            needed: 0,
            start: 0,
            row: 0,
        });
    }
    let across = if row_length? > 0 { row_length? } else { width };
    let row = across
        .checked_mul(pixel)?
        .checked_next_multiple_of(align?.max(1))?;
    let rows = if image_height > 0 {
        image_height
    } else {
        height
    };
    let images = skip_images.checked_add(depth - 1)?;
    let before = rows.checked_mul(images)?.checked_add(skip_rows?)?;
    let last = before.checked_add(height - 1)?.checked_mul(row)?;
    let start = skip_pixels?.checked_mul(pixel)?;
    Some(Layout {
        needed: last
            .checked_add(start)?
            .checked_add(width.checked_mul(pixel)?)?,
        start: skip_rows?.checked_mul(row)?.checked_add(start)?,
        row,
    })
}

/// ES 3 wants to know exactly how big the numbers of a picture are. WebGL 1 pages
/// only say what they are.
fn exact_format(second: bool, internal: i32, format: u32, kind: u32) -> i32 {
    let exact = match (format, kind) {
        _ if second || internal as u32 != format => return internal,
        (glow::RGBA, glow::FLOAT) => glow::RGBA32F,
        (glow::RGB, glow::FLOAT) => glow::RGB32F,
        (glow::RGBA, glow::HALF_FLOAT) => glow::RGBA16F,
        (glow::RGB, glow::HALF_FLOAT) => glow::RGB16F,
        (glow::DEPTH_COMPONENT, glow::UNSIGNED_SHORT) => glow::DEPTH_COMPONENT16,
        (glow::DEPTH_COMPONENT, _) => glow::DEPTH_COMPONENT24,
        (glow::DEPTH_STENCIL, _) => glow::DEPTH24_STENCIL8,
        _ => return internal,
    };
    exact as i32
}

/// Multiplies colors by their alpha.
fn multiply(pixels: &mut [u8], format: u32) {
    let parts = if format == glow::RGBA { 4 } else { 2 };
    for pixel in pixels.chunks_exact_mut(parts) {
        let alpha = u32::from(pixel[parts - 1]);
        for part in &mut pixel[..parts - 1] {
            *part = ((u32::from(*part) * alpha + 127) / 255) as u8;
        }
    }
}

/// Turns rows around and multiplies colors by their alpha, if the page wants that. The
/// data stays as long as it is, because the driver reads all of it.
fn arrange(
    surface: &Surface,
    data: &mut [u8],
    place: &Layout,
    size: [i32; 3],
    format: u32,
    kind: u32,
) {
    let [width, height, _] = size.map(|length| usize::try_from(length).unwrap_or(0));
    let length = width * pixel_size(format, kind).unwrap_or(0);
    let has_alpha = matches!(format, glow::RGBA | glow::LUMINANCE_ALPHA);
    if surface.premultiply.get() && has_alpha && kind == glow::UNSIGNED_BYTE {
        for at in 0..height {
            let from = place.start + at * place.row;
            multiply(&mut data[from..from + length], format);
        }
    }
    if surface.flip.get() {
        for at in 0..height / 2 {
            let upper = place.start + at * place.row;
            let lower = place.start + (height - 1 - at) * place.row;
            let (above, below) = data.split_at_mut(lower);
            above[upper..upper + length].swap_with_slice(&mut below[..length]);
        }
    }
}

/// The form in which the numbers of a texture of this exact format can be sent.
fn sent_as(internal: u32) -> Option<(u32, u32)> {
    let (byte, short) = (glow::UNSIGNED_BYTE, glow::UNSIGNED_SHORT);
    Some(match internal {
        glow::R8 => (glow::RED, byte),
        glow::R8_SNORM => (glow::RED, glow::BYTE),
        glow::R16F => (glow::RED, glow::HALF_FLOAT),
        glow::R32F => (glow::RED, glow::FLOAT),
        glow::R8UI => (glow::RED_INTEGER, byte),
        glow::R8I => (glow::RED_INTEGER, glow::BYTE),
        glow::R16UI => (glow::RED_INTEGER, short),
        glow::R16I => (glow::RED_INTEGER, glow::SHORT),
        glow::R32UI => (glow::RED_INTEGER, glow::UNSIGNED_INT),
        glow::R32I => (glow::RED_INTEGER, glow::INT),
        glow::RG8 => (glow::RG, byte),
        glow::RG8_SNORM => (glow::RG, glow::BYTE),
        glow::RG16F => (glow::RG, glow::HALF_FLOAT),
        glow::RG32F => (glow::RG, glow::FLOAT),
        glow::RG8UI => (glow::RG_INTEGER, byte),
        glow::RG8I => (glow::RG_INTEGER, glow::BYTE),
        glow::RG16UI => (glow::RG_INTEGER, short),
        glow::RG16I => (glow::RG_INTEGER, glow::SHORT),
        glow::RG32UI => (glow::RG_INTEGER, glow::UNSIGNED_INT),
        glow::RG32I => (glow::RG_INTEGER, glow::INT),
        glow::RGB8 | glow::SRGB8 | glow::RGB565 => (glow::RGB, byte),
        glow::RGB8_SNORM => (glow::RGB, glow::BYTE),
        glow::RGB16F => (glow::RGB, glow::HALF_FLOAT),
        glow::R11F_G11F_B10F | glow::RGB9_E5 | glow::RGB32F => (glow::RGB, glow::FLOAT),
        glow::RGB8UI => (glow::RGB_INTEGER, byte),
        glow::RGB8I => (glow::RGB_INTEGER, glow::BYTE),
        glow::RGB16UI => (glow::RGB_INTEGER, short),
        glow::RGB16I => (glow::RGB_INTEGER, glow::SHORT),
        glow::RGB32UI => (glow::RGB_INTEGER, glow::UNSIGNED_INT),
        glow::RGB32I => (glow::RGB_INTEGER, glow::INT),
        glow::RGBA8 | glow::SRGB8_ALPHA8 | glow::RGB5_A1 | glow::RGBA4 => (glow::RGBA, byte),
        glow::RGBA8_SNORM => (glow::RGBA, glow::BYTE),
        glow::RGB10_A2 => (glow::RGBA, glow::UNSIGNED_INT_2_10_10_10_REV),
        glow::RGBA16F => (glow::RGBA, glow::HALF_FLOAT),
        glow::RGBA32F => (glow::RGBA, glow::FLOAT),
        glow::RGBA8UI => (glow::RGBA_INTEGER, byte),
        glow::RGBA8I => (glow::RGBA_INTEGER, glow::BYTE),
        glow::RGB10_A2UI => (glow::RGBA_INTEGER, glow::UNSIGNED_INT_2_10_10_10_REV),
        glow::RGBA16UI => (glow::RGBA_INTEGER, short),
        glow::RGBA16I => (glow::RGBA_INTEGER, glow::SHORT),
        glow::RGBA32UI => (glow::RGBA_INTEGER, glow::UNSIGNED_INT),
        glow::RGBA32I => (glow::RGBA_INTEGER, glow::INT),
        glow::DEPTH_COMPONENT16 => (glow::DEPTH_COMPONENT, short),
        glow::DEPTH_COMPONENT24 => (glow::DEPTH_COMPONENT, glow::UNSIGNED_INT),
        glow::DEPTH_COMPONENT32F => (glow::DEPTH_COMPONENT, glow::FLOAT),
        glow::DEPTH24_STENCIL8 => (glow::DEPTH_STENCIL, glow::UNSIGNED_INT_24_8),
        glow::DEPTH32F_STENCIL8 => (glow::DEPTH_STENCIL, glow::FLOAT_32_UNSIGNED_INT_24_8_REV),
        _ => return None,
    })
}

/// What a renderbuffer of this exact format holds.
fn holds(internal: u32) -> Option<Holds> {
    if internal == glow::STENCIL_INDEX8 {
        return Some(Holds::Stencil);
    }
    let (format, kind) = sent_as(internal)?;
    Some(match (format, kind) {
        (glow::DEPTH_COMPONENT, _) => Holds::Depth,
        (glow::DEPTH_STENCIL, _) => Holds::Both,
        (
            glow::RED_INTEGER | glow::RG_INTEGER | glow::RGB_INTEGER | glow::RGBA_INTEGER,
            glow::BYTE | glow::SHORT | glow::INT,
        ) => Holds::Whole,
        (glow::RED_INTEGER | glow::RG_INTEGER | glow::RGB_INTEGER | glow::RGBA_INTEGER, _) => {
            Holds::Natural
        }
        _ => Holds::Fractions,
    })
}

/// Lets `work` send rows without gaps, and puts back what the page has set.
fn without_gaps(gl: &glow::Context, work: impl FnOnce()) {
    let names = [
        glow::UNPACK_ALIGNMENT,
        glow::UNPACK_ROW_LENGTH,
        glow::UNPACK_SKIP_PIXELS,
        glow::UNPACK_SKIP_ROWS,
        glow::UNPACK_IMAGE_HEIGHT,
        glow::UNPACK_SKIP_IMAGES,
    ];
    // SAFETY: these only ask for numbers and set them.
    unsafe {
        let before = names.map(|name| gl.get_parameter_i32(name));
        for name in names {
            gl.pixel_store_i32(name, i32::from(name == glow::UNPACK_ALIGNMENT));
        }
        work();
        for (name, value) in names.into_iter().zip(before) {
            gl.pixel_store_i32(name, value);
        }
    }
}

/// Fills a level of a texture with zeros. New textures have whatever was in that memory
/// before, and a page must not see that.
fn fill_with_zeros(
    surface: &Surface,
    target: u32,
    level: i32,
    size: [i32; 3],
    sent: (u32, u32),
    deep: bool,
) {
    const MOST: usize = 1 << 22;
    let gl = surface.gl();
    let [width, height, depth] = size;
    let Some(pixel) = pixel_size(sent.0, sent.1).filter(|_| size.iter().all(|side| *side > 0))
    else {
        return;
    };
    let row = width as usize * pixel;
    let rows = (MOST / row).clamp(1, height as usize);
    let empty = vec![0; row * rows];
    without_gaps(gl, || {
        for layer in 0..depth {
            for top in (0..height).step_by(rows) {
                let down = (height - top).min(rows as i32);
                let data = glow::PixelUnpackData::Slice(Some(&empty[..row * down as usize]));
                // SAFETY: there are as many zeros as the driver reads.
                unsafe {
                    if deep {
                        gl.tex_sub_image_3d(
                            target, level, 0, top, layer, width, down, 1, sent.0, sent.1, data,
                        );
                    } else {
                        gl.tex_sub_image_2d(
                            target, level, 0, top, width, down, sent.0, sent.1, data,
                        );
                    }
                }
            }
        }
    });
}

/// Makes a texture with all its levels, which start out empty.
fn store(surface: &Surface, target: u32, levels: i32, internal: u32, size: [i32; 3], deep: bool) {
    let Some(sent) = sent_as(internal) else {
        surface.fail(glow::INVALID_ENUM);
        return;
    };
    if surface.unpack_buffer.get() != 0 {
        // The zeros would come from the page's buffer.
        // SAFETY: this only unbinds it, and the end of this function binds it again.
        unsafe { surface.gl().bind_buffer(glow::PIXEL_UNPACK_BUFFER, None) };
    }
    surface.keep_errors();
    let gl = surface.gl();
    let [width, height, depth] = size;
    // SAFETY: this reads no memory of the page.
    let error = unsafe {
        match deep {
            true => gl.tex_storage_3d(target, levels, internal, width, height, depth),
            false => gl.tex_storage_2d(target, levels, internal, width, height),
        }
        gl.get_error()
    };
    if error == glow::NO_ERROR {
        let is_cube = target == glow::TEXTURE_CUBE_MAP;
        let faces = if is_cube { 6 } else { 1 };
        for level in 0..levels {
            let smaller = |side: i32| (side >> level.min(30)).max(1);
            let layers = if target == glow::TEXTURE_3D {
                smaller(depth)
            } else {
                depth
            };
            let size = [smaller(width), smaller(height), layers];
            for face in 0..faces {
                let target = if is_cube {
                    glow::TEXTURE_CUBE_MAP_POSITIVE_X + face
                } else {
                    target
                };
                fill_with_zeros(surface, target, level, size, sent, deep);
            }
        }
    } else {
        surface.fail(error);
    }
    if let Some(name) = NonZeroU32::new(surface.unpack_buffer.get()) {
        // SAFETY: the name is the one that was bound before.
        unsafe { gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(glow::NativeBuffer(name))) };
    }
}

/// Makes the memory of the renderbuffer that is bound, which starts out empty.
fn store_render(
    this: &JsValue,
    samples: Option<i32>,
    format: u32,
    width: i32,
    height: i32,
) -> JsResult<JsValue> {
    let surface = surface(this)?;
    // WebGL 1 doesn't say how big its depth and stencil are.
    let format = match format {
        glow::DEPTH_STENCIL => glow::DEPTH24_STENCIL8,
        format => format,
    };
    let Some(holds) = holds(format) else {
        surface.fail(glow::INVALID_ENUM);
        return NOTHING;
    };
    surface.keep_errors();
    let (gl, target) = (surface.gl(), glow::RENDERBUFFER);
    // SAFETY: this reads no memory of the page.
    let error = unsafe {
        match samples {
            Some(count) => {
                gl.renderbuffer_storage_multisample(target, count, format, width, height);
            }
            None => gl.renderbuffer_storage(target, format, width, height),
        }
        gl.get_error()
    };
    if error != glow::NO_ERROR {
        surface.fail(error);
    } else if width > 0 && height > 0 {
        surface
            .driver
            .empty_renderbuffer(surface.masks.get(), holds);
    }
    NOTHING
}

/// Turns the colors of a picture into what a page wants a texture to have. Nothing for
/// what Crust can't do.
fn packed(colors: &[u8], format: u32, kind: u32) -> Option<Vec<u8>> {
    let (pixels, _) = colors.as_chunks::<4>();
    let short = |pack: fn(u16, u16, u16, u16) -> u16| {
        let pixels = pixels.iter().map(|pixel| pixel.map(u16::from));
        let packed = pixels.map(|[red, green, blue, alpha]| pack(red, green, blue, alpha));
        Some(packed.flat_map(u16::to_le_bytes).collect())
    };
    match (format, kind) {
        (glow::RGB, glow::UNSIGNED_SHORT_5_6_5) => {
            return short(|red, green, blue, _| (red >> 3) << 11 | (green >> 2) << 5 | blue >> 3);
        }
        (glow::RGBA, glow::UNSIGNED_SHORT_4_4_4_4) => {
            return short(|red, green, blue, alpha| {
                (red >> 4) << 12 | (green >> 4) << 8 | (blue >> 4) << 4 | alpha >> 4
            });
        }
        (glow::RGBA, glow::UNSIGNED_SHORT_5_5_5_1) => {
            return short(|red, green, blue, alpha| {
                (red >> 3) << 11 | (green >> 3) << 6 | (blue >> 3) << 1 | alpha >> 7
            });
        }
        _ => {}
    }
    let parts: &[usize] = match format {
        glow::RGBA | glow::RGBA_INTEGER => &[0, 1, 2, 3],
        glow::RGB | glow::RGB_INTEGER => &[0, 1, 2],
        glow::RG | glow::RG_INTEGER => &[0, 1],
        glow::RED | glow::RED_INTEGER | glow::LUMINANCE => &[0],
        glow::LUMINANCE_ALPHA => &[0, 3],
        glow::ALPHA => &[3],
        _ => return None,
    };
    let parts = pixels
        .iter()
        .flat_map(|pixel| parts.iter().map(|part| pixel[*part]));
    Some(match kind {
        glow::UNSIGNED_BYTE => parts.collect(),
        glow::FLOAT => parts
            .flat_map(|part| (f32::from(part) / 255.0).to_le_bytes())
            .collect(),
        glow::HALF_FLOAT => parts.flat_map(|part| half(part).to_le_bytes()).collect(),
        _ => return None,
    })
}

/// A part of a color, from 0 to 255, as a half float from 0 to 1.
fn half(part: u8) -> u16 {
    if part == 0 {
        return 0;
    }
    let value = f32::from(part) / 255.0;
    let power = value.log2().floor();
    let rest = (value / power.exp2() - 1.0) * 1024.0;
    (((power + 15.0) as u16) << 10) + rest.round() as u16
}

/// Sends a picture that a page shows, or the colors of an `ImageData`: target, level,
/// internal, x, y, z, format, kind, the picture, width, height, whether it's a part,
/// whether it has depth, what an `ImageBitmap` keeps (0 for other pictures, 1 for
/// multiplied colors, 2 for plain ones). Without a size, it sends all of a picture.
/// False, if the picture is from a site that doesn't let the page read it.
fn send_image(this: &JsValue, given: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let surface = surface(this)?;
    let (target, level, internal) = (
        u(given, 0, context)?,
        i(given, 1, context)?,
        i(given, 2, context)?,
    );
    let [x, y, z] = whole_numbers(given, 3, context)?;
    let (format, mut kind) = (u(given, 6, context)?, u(given, 7, context)?);
    let [mut width, mut height] = whole_numbers(given, 9, context)?;
    let (is_part, has_depth) = (b(given, 11, context)?, b(given, 12, context)?);
    let (flips, multiplies) = match i(given, 13, context)? {
        0 => (surface.flip.get(), surface.premultiply.get()),
        keeps => (false, keeps == 1),
    };
    let picture = given.get_or_undefined(8);
    // Pictures have their colors multiplied already, and an `ImageData` doesn't.
    let (colors, across, multiplied) = match bytes(picture, context) {
        Ok(Some(data)) => (data, width, false),
        _ => {
            let Some((pixels, clean)) = source(picture)? else {
                surface.fail(glow::INVALID_VALUE);
                return Ok(true.into());
            };
            if !clean {
                return Ok(false.into());
            }
            let (across, down) = (pixels.0.width() as i32, pixels.0.height() as i32);
            width = if width > 0 { width } else { across };
            height = if height > 0 { height } else { down };
            if width > across || height > down {
                surface.fail(glow::INVALID_OPERATION);
                return Ok(true.into());
            }
            (pixels.0.data().to_vec(), across, true)
        }
    };
    if kind == 0x8D61 {
        kind = glow::HALF_FLOAT;
    }
    let row = usize::try_from(across).unwrap_or(0) * 4;
    let length = usize::try_from(width).unwrap_or(0) * 4;
    let rows = usize::try_from(height).unwrap_or(0);
    if row == 0 || rows == 0 || colors.len() < row * rows {
        surface.fail(glow::INVALID_VALUE);
        return Ok(true.into());
    }
    let mut wanted = Vec::with_capacity(length * rows);
    for at in 0..rows {
        let at = if flips { rows - 1 - at } else { at };
        wanted.extend_from_slice(&colors[at * row..at * row + length]);
    }
    drop(colors);
    match (multiplies, multiplied) {
        (true, false) => multiply(&mut wanted, glow::RGBA),
        (false, true) => {
            let (pixels, _) = wanted.as_chunks_mut::<4>();
            for pixel in pixels
                .iter_mut()
                .filter(|pixel| !matches!(pixel[3], 0 | 255))
            {
                let alpha = u32::from(pixel[3]);
                for part in &mut pixel[..3] {
                    *part = ((u32::from(*part) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        _ => {}
    }
    let Some(data) = packed(&wanted, format, kind).filter(|_| surface.unpack_buffer.get() == 0)
    else {
        surface.fail(glow::INVALID_OPERATION);
        return Ok(true.into());
    };
    let gl = surface.gl();
    let internal = exact_format(surface.second, internal, format, kind);
    let pixels = glow::PixelUnpackData::Slice(Some(&data));
    // SAFETY: the data is exactly as long as a picture of this size without gaps.
    without_gaps(gl, || unsafe {
        match (is_part, has_depth) {
            (false, false) => gl.tex_image_2d(
                target, level, internal, width, height, 0, format, kind, pixels,
            ),
            (true, false) => {
                gl.tex_sub_image_2d(target, level, x, y, width, height, format, kind, pixels);
            }
            (false, true) => gl.tex_image_3d(
                target, level, internal, width, height, 1, 0, format, kind, pixels,
            ),
            (true, true) => gl.tex_sub_image_3d(
                target, level, x, y, z, width, height, 1, format, kind, pixels,
            ),
        }
    });
    Ok(true.into())
}

/// Sends a picture to a texture: `given` is target, level, internal format or x, …
/// as `webgl.js` sorts them: target, level, internal, x, y, z, width, height, depth,
/// format, kind, data, whether it's a part, whether it has depth.
fn send_picture(this: &JsValue, given: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let surface = surface(this)?;
    let (target, level, internal) = (
        u(given, 0, context)?,
        i(given, 1, context)?,
        i(given, 2, context)?,
    );
    let [x, y, z] = [
        i(given, 3, context)?,
        i(given, 4, context)?,
        i(given, 5, context)?,
    ];
    let size = [
        i(given, 6, context)?,
        i(given, 7, context)?,
        i(given, 8, context)?,
    ];
    let (format, mut kind) = (u(given, 9, context)?, u(given, 10, context)?);
    let (is_part, has_depth) = (b(given, 12, context)?, b(given, 13, context)?);
    let source = given.get_or_undefined(11);
    let offset = source
        .as_number()
        .filter(|_| surface.unpack_buffer.get() != 0);
    let data = if offset.is_some() {
        None
    } else {
        bytes(source, context)?
    };
    // WebGL 1 has its own number for half floats.
    if kind == 0x8D61 {
        kind = glow::HALF_FLOAT;
    }
    let gl = surface.gl();
    let Some(pixel) = pixel_size(format, kind) else {
        surface.fail(glow::INVALID_ENUM);
        return NOTHING;
    };
    let place = layout(gl, false, size, pixel);
    let needed = place.as_ref().map(|place| place.needed);
    let fits = needed.is_some_and(|needed| data.as_ref().is_none_or(|data| data.len() >= needed));
    // WebGL doesn't turn around or multiply what has depth.
    let arranges = surface.flip.get() || surface.premultiply.get();
    if arranges && has_depth && (data.is_some() || offset.is_some()) {
        surface.fail(glow::INVALID_OPERATION);
        return NOTHING;
    }
    let needs_data = is_part && offset.is_none() && data.is_none();
    if !fits || needs_data || (offset.is_none() && surface.unpack_buffer.get() != 0) {
        surface.fail(if needed.is_none() {
            glow::INVALID_VALUE
        } else {
            glow::INVALID_OPERATION
        });
        return NOTHING;
    }
    let data = data.map(|mut data| {
        if let Some(place) = place.filter(|place| place.needed > 0 && arranges) {
            arrange(&surface, &mut data, &place, size, format, kind);
        }
        data
    });
    let starts_empty = !is_part && data.is_none() && offset.is_none();
    if starts_empty {
        surface.keep_errors();
    }
    let pixels = match offset {
        Some(offset) => glow::PixelUnpackData::BufferOffset(offset as u32),
        None => glow::PixelUnpackData::Slice(data.as_deref()),
    };
    let internal = exact_format(surface.second, internal, format, kind);
    let [width, height, depth] = size;
    // SAFETY: the data was found to be big enough, and the driver checks the rest.
    unsafe {
        match (is_part, has_depth) {
            (false, false) => gl.tex_image_2d(
                target, level, internal, width, height, 0, format, kind, pixels,
            ),
            (true, false) => {
                gl.tex_sub_image_2d(target, level, x, y, width, height, format, kind, pixels)
            }
            (false, true) => gl.tex_image_3d(
                target, level, internal, width, height, depth, 0, format, kind, pixels,
            ),
            (true, true) => gl.tex_sub_image_3d(
                target, level, x, y, z, width, height, depth, format, kind, pixels,
            ),
        }
    }
    // SAFETY: this only asks.
    if starts_empty {
        match unsafe { gl.get_error() } {
            glow::NO_ERROR => {
                fill_with_zeros(&surface, target, level, size, (format, kind), has_depth);
            }
            error => surface.fail(error),
        }
    }
    NOTHING
}

// --- Things -------------------------------------------------------------------

fn wrap(
    this: &JsValue,
    kind: u32,
    name: Option<NonZeroU32>,
    context: &mut Context,
) -> JsResult<JsValue> {
    let Some(name) = name else {
        return Ok(JsValue::null());
    };
    let (owner, kinds) = drawing(this, |drawing| {
        (Rc::clone(&drawing.surface), drawing.kinds.clone())
    })?;
    let proto = kinds.get(kind, context)?.as_object();
    let thing = Thing {
        owner,
        kind,
        name: Cell::new(Some(name)),
        used: Cell::new(false),
    };
    let object = JsObject::from_proto_and_data(proto, thing);
    drawing(this, |drawing| {
        drawing
            .things
            .borrow_mut()
            .insert((kind, name.get()), object.clone())
    })?;
    Ok(object.into())
}

/// The thing that scripts know by this name of the driver.
fn known(this: &JsValue, kind: u32, name: i32) -> JsResult<JsValue> {
    let found = drawing(this, |drawing| {
        drawing.things.borrow().get(&(kind, name as u32)).cloned()
    })?;
    Ok(found.map_or_else(JsValue::null, JsValue::from))
}

/// Takes a thing away from scripts, and gives back its name.
fn forget(this: &JsValue, value: &JsValue, kind: u32) -> JsResult<Option<NonZeroU32>> {
    let surface = surface(this)?;
    let Ok(Some(found)) = name(&surface, value, kind) else {
        return Ok(None);
    };
    if let Some(object) = value.as_object()
        && let Some(thing) = object.downcast_ref::<Thing>()
    {
        thing.name.set(None);
    }
    drawing(this, |drawing| {
        drawing.things.borrow_mut().remove(&(kind, found.get()))
    })?;
    Ok(Some(found))
}

/// Functions that only hand numbers to the driver.
macro_rules! plain {
    ($($name:literal $call:ident ($($given:ident: $read:ident),*);)*) => {
        [$(($name, |this, given, context| {
            let _ = (given.len(), &context);
            let at = 0;
            $(let $given = $read(given, at, context)?; let at = at + 1;)*
            let _ = at;
            let surface = surface(this)?;
            // SAFETY: these functions read no memory of the page.
            unsafe { surface.gl().$call($($given),*) };
            NOTHING
        })),*]
    };
}

/// Functions that make a thing, and that take it away again.
macro_rules! things {
    ($($make:literal $create:ident $drop:literal $delete:ident $check:literal $kind:ident $native:ident;)*) => {
        [$(
            ($make, |this, _, context| {
                let surface = surface(this)?;
                // SAFETY: this only asks for a new name.
                let made = unsafe { surface.gl().$create() }.ok();
                wrap(this, $kind, made.map(|made| made.0), context)
            }),
            ($drop, |this, given, _| {
                if let Some(name) = forget(this, given.get_or_undefined(0), $kind)? {
                    let surface = surface(this)?;
                    unbind(&surface, $kind, name.get());
                    // SAFETY: the name is one that the driver gave out.
                    unsafe { surface.gl().$delete(glow::$native(name)) };
                }
                NOTHING
            }),
            ($check, |this, given, _| {
                let object = given.get_or_undefined(0).as_object();
                let thing = object.as_ref().and_then(|object| object.downcast_ref::<Thing>());
                let surface = surface(this)?;
                let is = thing.is_some_and(|thing| {
                    thing.kind == $kind
                        && thing.name.get().is_some()
                        && Rc::ptr_eq(&thing.owner, &surface)
                        && (thing.used.get() || !BOUND_FIRST.contains(&$kind))
                });
                Ok(is.into())
            }),
        )*]
    };
}

/// The driver unbinds what it deletes, so it's no longer there for draw calls.
fn unbind(surface: &Surface, kind: u32, name: u32) {
    if kind == BUFFER {
        surface.vertices(|arrays| {
            arrays
                .sources
                .iter_mut()
                .filter(|source| **source == name)
                .for_each(|source| *source = 0);
            if arrays.elements == name {
                arrays.elements = 0;
            }
        });
        for bound in [
            &surface.array_buffer,
            &surface.unpack_buffer,
            &surface.pack_buffer,
        ] {
            if bound.get() == name {
                bound.set(0);
            }
        }
    }
    if kind == VERTICES {
        surface.arrays.borrow_mut().remove(&name);
        if surface.array_object.get() == name {
            surface.array_object.set(0);
        }
    }
    if kind == FRAME {
        surface.driver.leave(name);
    }
}

/// A uniform's place, if it's one of this context and of the program as it is
/// linked now. Others are refused, and null is skipped.
fn place(
    surface: &Rc<Surface>,
    value: &JsValue,
    program: u32,
) -> JsResult<Option<glow::UniformLocation>> {
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let place = object.downcast_ref::<Place>();
    let place = place.ok_or_else(|| wrong("This is no place of a uniform"))?;
    let current = (program, surface.link_of(program));
    if !Rc::ptr_eq(&place.owner, surface) || place.program != current {
        surface.fail(glow::INVALID_OPERATION);
        return Ok(None);
    }
    Ok(Some(place.place))
}

/// Things that the driver only makes when they are first bound.
const BOUND_FIRST: [u32; 7] = [BUFFER, TEXTURE, FRAME, RENDER, VERTICES, QUERY, FEEDBACK];

/// Notes that a thing was bound.
fn note_use(value: &JsValue) {
    let object = value.as_object();
    if let Some(thing) = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Thing>())
    {
        thing.used.set(true);
    }
}

/// A name as GLSL has them. Others are an error, and the driver can't take them.
fn good_name(surface: &Surface, name: &str) -> bool {
    let most = if surface.second { 1024 } else { 256 };
    let good = name.len() <= most
        && name.bytes().all(|letter| {
            matches!(letter, b' '..=b'~')
                && !matches!(letter, b'"' | b'$' | b'\'' | b'@' | b'\\' | 0x60)
        });
    if !good {
        surface.fail(glow::INVALID_VALUE);
    }
    good
}

/// Names that WebGL keeps for itself.
fn reserved(name: &str) -> bool {
    name.starts_with("webgl_") || name.starts_with("_webgl_")
}

macro_rules! uniforms {
    ($($one:literal $set:ident ($($given:ident)*) $read:ident, $many:literal $set_many:ident $read_many:ident $size:literal;)*) => {
        [$(
            ($one, |this, given, context| {
                let mut at = 1;
                $(let $given = $read(given, at, context)?; at += 1;)*
                let _ = at;
                let surface = surface(this)?;
                if let Some(place) = place(&surface, given.get_or_undefined(0), surface.program.get())? {
                    // SAFETY: these functions read no memory of the page.
                    unsafe { surface.gl().$set(Some(&place), $($given),*) };
                }
                NOTHING
            }),
            ($many, |this, given, context| {
                let values = $read_many(given.get_or_undefined(1), context)?;
                let values = numbers_part(values, given, 2, context)?;
                let surface = surface(this)?;
                let Some(place) = place(&surface, given.get_or_undefined(0), surface.program.get())? else {
                    return NOTHING;
                };
                if values.is_empty() || !values.len().is_multiple_of($size) {
                    surface.fail(glow::INVALID_VALUE);
                    return NOTHING;
                }
                // SAFETY: the driver gets as many numbers as there are.
                unsafe { surface.gl().$set_many(Some(&place), &values) };
                NOTHING
            }),
        )*]
    };
}

macro_rules! matrices {
    ($($name:literal $call:ident $size:literal;)*) => {
        [$(($name, |this, given, context| {
            let values = floats(given.get_or_undefined(2), context)?;
            let values = numbers_part(values, given, 3, context)?;
            let turned = given.get_or_undefined(1).to_boolean();
            let surface = surface(this)?;
            let Some(place) = place(&surface, given.get_or_undefined(0), surface.program.get())? else {
                return NOTHING;
            };
            if values.is_empty() || !values.len().is_multiple_of($size) || (turned && !surface.second) {
                surface.fail(glow::INVALID_VALUE);
                return NOTHING;
            }
            // SAFETY: the driver gets as many numbers as there are.
            unsafe { surface.gl().$call(Some(&place), turned, &values) };
            NOTHING
        })),*]
    };
}

fn whole(value: &JsValue, context: &mut Context) -> JsResult<Vec<i32>> {
    list(value, context, JsValue::to_i32)
}

fn natural(value: &JsValue, context: &mut Context) -> JsResult<Vec<u32>> {
    list(value, context, JsValue::to_u32)
}

const PLAIN: [(&str, Work); 44] = plain! {
    "activeTexture" active_texture(a: u);
    "blendColor" blend_color(a: f, c: f, d: f, e: f);
    "blendEquation" blend_equation(a: u);
    "blendEquationSeparate" blend_equation_separate(a: u, c: u);
    "blendFunc" blend_func(a: u, c: u);
    "blendFuncSeparate" blend_func_separate(a: u, c: u, d: u, e: u);
    "clearColor" clear_color(a: f, c: f, d: f, e: f);
    "clearDepth" clear_depth_f32(a: f);
    "clearStencil" clear_stencil(a: i);
    "cullFace" cull_face(a: u);
    "depthFunc" depth_func(a: u);
    "depthRange" depth_range_f32(a: f, c: f);
    "disable" disable(a: u);
    "enable" enable(a: u);
    "finish" finish();
    "flush" flush();
    "frontFace" front_face(a: u);
    "generateMipmap" generate_mipmap(a: u);
    "hint" hint(a: u, c: u);
    "lineWidth" line_width(a: f);
    "polygonOffset" polygon_offset(a: f, c: f);
    "sampleCoverage" sample_coverage(a: f, c: b);
    "scissor" scissor(a: i, c: i, d: i, e: i);
    "stencilFunc" stencil_func(a: u, c: i, d: u);
    "stencilFuncSeparate" stencil_func_separate(a: u, c: u, d: i, e: u);
    "stencilOp" stencil_op(a: u, c: u, d: u);
    "stencilOpSeparate" stencil_op_separate(a: u, c: u, d: u, e: u);
    "texParameterf" tex_parameter_f32(a: u, c: u, d: f);
    "texParameteri" tex_parameter_i32(a: u, c: u, d: i);
    "viewport" viewport(a: i, c: i, d: i, e: i);
    "vertexAttrib1f" vertex_attrib_1_f32(a: u, c: f);
    "vertexAttrib2f" vertex_attrib_2_f32(a: u, c: f, d: f);
    "vertexAttrib3f" vertex_attrib_3_f32(a: u, c: f, d: f, e: f);
    "vertexAttrib4f" vertex_attrib_4_f32(a: u, c: f, d: f, e: f, g: f);
    "vertexAttribI4i" vertex_attrib_4_i32(a: u, c: i, d: i, e: i, g: i);
    "vertexAttribI4ui" vertex_attrib_4_u32(a: u, c: u, d: u, e: u, g: u);
    "vertexAttribDivisor" vertex_attrib_divisor(a: u, c: u);
    "copyBufferSubData" copy_buffer_sub_data(a: u, c: u, d: i, e: i, g: i);
    "readBufferOf" read_buffer(a: u);
    "beginTransformFeedback" begin_transform_feedback(a: u);
    "endTransformFeedback" end_transform_feedback();
    "pauseTransformFeedback" pause_transform_feedback();
    "resumeTransformFeedback" resume_transform_feedback();
    "endQuery" end_query(a: u);
};

const THINGS: [(&str, Work); 30] = things! {
    "createBuffer" create_buffer "deleteBuffer" delete_buffer "isBuffer" BUFFER NativeBuffer;
    "createTexture" create_texture "deleteTexture" delete_texture "isTexture" TEXTURE NativeTexture;
    "createFramebuffer" create_framebuffer "deleteFramebuffer" delete_framebuffer "isFramebuffer" FRAME NativeFramebuffer;
    "createRenderbuffer" create_renderbuffer "deleteRenderbuffer" delete_renderbuffer "isRenderbuffer" RENDER NativeRenderbuffer;
    "createProgram" create_program "deleteProgram" delete_program "isProgram" PROGRAM NativeProgram;
    "createVertexArray" create_vertex_array "deleteVertexArray" delete_vertex_array "isVertexArray" VERTICES NativeVertexArray;
    "createSampler" create_sampler "deleteSampler" delete_sampler "isSampler" SAMPLER NativeSampler;
    "createQuery" create_query "deleteQuery" delete_query "isQuery" QUERY NativeQuery;
    "createTransformFeedback" create_transform_feedback "deleteTransformFeedback" delete_transform_feedback "isTransformFeedback" FEEDBACK NativeTransformFeedback;
    "createNothing" create_buffer "deleteShader" delete_shader "isShader" SHADER NativeShader;
};

const UNIFORMS: [(&str, Work); 24] = uniforms! {
    "uniform1f" uniform_1_f32(a) f, "uniform1fv" uniform_1_f32_slice floats 1;
    "uniform2f" uniform_2_f32(a c) f, "uniform2fv" uniform_2_f32_slice floats 2;
    "uniform3f" uniform_3_f32(a c d) f, "uniform3fv" uniform_3_f32_slice floats 3;
    "uniform4f" uniform_4_f32(a c d e) f, "uniform4fv" uniform_4_f32_slice floats 4;
    "uniform1i" uniform_1_i32(a) i, "uniform1iv" uniform_1_i32_slice whole 1;
    "uniform2i" uniform_2_i32(a c) i, "uniform2iv" uniform_2_i32_slice whole 2;
    "uniform3i" uniform_3_i32(a c d) i, "uniform3iv" uniform_3_i32_slice whole 3;
    "uniform4i" uniform_4_i32(a c d e) i, "uniform4iv" uniform_4_i32_slice whole 4;
    "uniform1ui" uniform_1_u32(a) u, "uniform1uiv" uniform_1_u32_slice natural 1;
    "uniform2ui" uniform_2_u32(a c) u, "uniform2uiv" uniform_2_u32_slice natural 2;
    "uniform3ui" uniform_3_u32(a c d) u, "uniform3uiv" uniform_3_u32_slice natural 3;
    "uniform4ui" uniform_4_u32(a c d e) u, "uniform4uiv" uniform_4_u32_slice natural 4;
};

const MATRICES: [(&str, Work); 9] = matrices! {
    "uniformMatrix2fv" uniform_matrix_2_f32_slice 4;
    "uniformMatrix3fv" uniform_matrix_3_f32_slice 9;
    "uniformMatrix4fv" uniform_matrix_4_f32_slice 16;
    "uniformMatrix2x3fv" uniform_matrix_2x3_f32_slice 6;
    "uniformMatrix3x2fv" uniform_matrix_3x2_f32_slice 6;
    "uniformMatrix2x4fv" uniform_matrix_2x4_f32_slice 8;
    "uniformMatrix4x2fv" uniform_matrix_4x2_f32_slice 8;
    "uniformMatrix3x4fv" uniform_matrix_3x4_f32_slice 12;
    "uniformMatrix4x3fv" uniform_matrix_4x3_f32_slice 12;
};

/// Refuses objects that never came from a WebGL context.
fn expect_thing(value: &JsValue) -> JsResult<()> {
    let is_thing = match value.as_object() {
        Some(object) => object.downcast_ref::<Thing>().is_some(),
        None => value.is_null_or_undefined(),
    };
    if is_thing {
        Ok(())
    } else {
        Err(wrong("This is no object of a WebGL context"))
    }
}

/// Runs `work` with a thing's name, or not at all if the thing isn't one of this
/// context.
fn with_name(
    this: &JsValue,
    value: &JsValue,
    kind: u32,
    work: impl FnOnce(&Surface, Option<NonZeroU32>),
) -> JsResult<JsValue> {
    let surface = surface(this)?;
    expect_thing(value)?;
    if let Ok(name) = name(&surface, value, kind) {
        work(&surface, name);
    }
    NOTHING
}

/// Like `with_name`, for functions that can't do without the thing.
fn with_one<R: Into<JsValue>>(
    this: &JsValue,
    value: &JsValue,
    kind: u32,
    work: impl FnOnce(&Surface, NonZeroU32) -> R,
) -> JsResult<JsValue> {
    let surface = surface(this)?;
    if value.is_null_or_undefined() {
        return Err(wrong("This needs an object of the context"));
    }
    expect_thing(value)?;
    match name(&surface, value, kind) {
        Ok(Some(name)) => Ok(work(&surface, name).into()),
        _ => Ok(JsValue::null()),
    }
}

fn number(name: Option<NonZeroU32>) -> u32 {
    name.map_or(0, NonZeroU32::get)
}

fn bind_buffer(surface: &Surface, target: u32, name: Option<NonZeroU32>) {
    match target {
        glow::ARRAY_BUFFER => surface.array_buffer.set(number(name)),
        glow::ELEMENT_ARRAY_BUFFER => surface.vertices(|arrays| arrays.elements = number(name)),
        glow::PIXEL_UNPACK_BUFFER => surface.unpack_buffer.set(number(name)),
        glow::PIXEL_PACK_BUFFER => surface.pack_buffer.set(number(name)),
        _ => {}
    }
}

/// Where the numbers of a vertex come from. They have to be in a buffer.
fn point_to(surface: &Surface, index: u32, offset: i32) -> bool {
    let source = surface.array_buffer.get();
    if index as usize >= MOST_ATTRIBUTES || offset < 0 || (source == 0 && offset != 0) {
        surface.fail(if source == 0 {
            glow::INVALID_OPERATION
        } else {
            glow::INVALID_VALUE
        });
        return false;
    }
    surface.vertices(|arrays| {
        arrays.sources[index as usize] = source;
        arrays.offsets[index as usize] = offset;
    });
    source != 0
}

/// Draws, if everything that the driver would read is there.
fn draw(
    this: &JsValue,
    with_elements: bool,
    offset: i32,
    work: impl FnOnce(&glow::Context),
) -> JsResult<JsValue> {
    let surface = surface(this)?;
    if offset < 0 {
        surface.fail(glow::INVALID_VALUE);
    } else if surface.program.get() == 0 {
        surface.fail(glow::INVALID_OPERATION);
    } else if surface.can_draw(with_elements) {
        let gl = surface.gl();
        surface.begin();
        work(gl);
        changed(this, &surface)?;
    }
    NOTHING
}

fn information(size: i32, kind: u32, name: &str, context: &mut Context) -> JsValue {
    let facts = [size.into(), kind.into(), JsString::from(name).into()];
    JsArray::from_iter(facts, context).into()
}

/// Questions that have a list of answers, which `numbers` doesn't take.
const LISTS: [u32; 3] = [
    glow::COMPRESSED_TEXTURE_FORMATS,
    glow::PROGRAM_BINARY_FORMATS,
    glow::SHADER_BINARY_FORMATS,
];

/// What can be asked of textures and samplers. Each has one answer.
const TEXTURE_NUMBERS: [u32; 14] = [
    glow::TEXTURE_MAG_FILTER,
    glow::TEXTURE_MIN_FILTER,
    glow::TEXTURE_WRAP_S,
    glow::TEXTURE_WRAP_T,
    glow::TEXTURE_WRAP_R,
    glow::TEXTURE_BASE_LEVEL,
    glow::TEXTURE_MAX_LEVEL,
    glow::TEXTURE_COMPARE_FUNC,
    glow::TEXTURE_COMPARE_MODE,
    glow::TEXTURE_MIN_LOD,
    glow::TEXTURE_MAX_LOD,
    glow::TEXTURE_IMMUTABLE_FORMAT,
    glow::TEXTURE_IMMUTABLE_LEVELS,
    glow::TEXTURE_MAX_ANISOTROPY_EXT,
];

/// What can be asked of programs. Each has one answer.
const PROGRAM_NUMBERS: [u32; 9] = [
    glow::DELETE_STATUS,
    glow::LINK_STATUS,
    glow::VALIDATE_STATUS,
    glow::ATTACHED_SHADERS,
    glow::ACTIVE_ATTRIBUTES,
    glow::ACTIVE_UNIFORMS,
    glow::TRANSFORM_FEEDBACK_BUFFER_MODE,
    glow::TRANSFORM_FEEDBACK_VARYINGS,
    glow::ACTIVE_UNIFORM_BLOCKS,
];

/// What can be asked of the parts of framebuffers. Each has one answer.
const FRAME_NUMBERS: [u32; 12] = [
    glow::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE,
    glow::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME,
    glow::FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL,
    glow::FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE,
    glow::FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER,
    glow::FRAMEBUFFER_ATTACHMENT_RED_SIZE,
    glow::FRAMEBUFFER_ATTACHMENT_GREEN_SIZE,
    glow::FRAMEBUFFER_ATTACHMENT_BLUE_SIZE,
    glow::FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE,
    glow::FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE,
    glow::FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE,
    glow::FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE,
];

/// What is bound at numbered places. Each has one answer.
const INDEXED: [u32; 6] = [
    glow::TRANSFORM_FEEDBACK_BUFFER_BINDING,
    glow::TRANSFORM_FEEDBACK_BUFFER_START,
    glow::TRANSFORM_FEEDBACK_BUFFER_SIZE,
    glow::UNIFORM_BUFFER_BINDING,
    glow::UNIFORM_BUFFER_START,
    glow::UNIFORM_BUFFER_SIZE,
];

/// How to ask which buffer a target has.
fn binding_of(target: u32) -> Option<u32> {
    Some(match target {
        glow::ARRAY_BUFFER => glow::ARRAY_BUFFER_BINDING,
        glow::ELEMENT_ARRAY_BUFFER => glow::ELEMENT_ARRAY_BUFFER_BINDING,
        glow::COPY_READ_BUFFER => glow::COPY_READ_BUFFER_BINDING,
        glow::COPY_WRITE_BUFFER => glow::COPY_WRITE_BUFFER_BINDING,
        glow::PIXEL_PACK_BUFFER => glow::PIXEL_PACK_BUFFER_BINDING,
        glow::PIXEL_UNPACK_BUFFER => glow::PIXEL_UNPACK_BUFFER_BINDING,
        glow::TRANSFORM_FEEDBACK_BUFFER => glow::TRANSFORM_FEEDBACK_BUFFER_BINDING,
        glow::UNIFORM_BUFFER => glow::UNIFORM_BUFFER_BINDING,
        _ => return None,
    })
}

/// Whether a program has an attribute, uniform, block or varying with this index.
/// Asking the driver for one that isn't there gives nonsense.
fn within(surface: &Surface, program: glow::Program, count: u32, index: u32) -> bool {
    // SAFETY: this only asks.
    let there = unsafe { surface.gl().get_program_parameter_i32(program, count) };
    let is = i64::from(index) < i64::from(there);
    if !is {
        surface.fail(glow::INVALID_VALUE);
    }
    is
}

/// A program of this context. Scripts must not hand over `null`.
fn program_of(this: &JsValue, value: &JsValue) -> JsResult<Option<(Rc<Surface>, glow::Program)>> {
    let surface = surface(this)?;
    if value.is_null_or_undefined() {
        return Err(wrong("This needs an object of the context"));
    }
    expect_thing(value)?;
    Ok(match name(&surface, value, PROGRAM) {
        Ok(Some(name)) => Some((surface, glow::NativeProgram(name))),
        _ => None,
    })
}

/// N whole numbers, from `at` on.
fn whole_numbers<const N: usize>(
    given: &[JsValue],
    at: usize,
    context: &mut Context,
) -> JsResult<[i32; N]> {
    let mut numbers = [0; N];
    for (place, number) in numbers.iter_mut().enumerate() {
        *number = i(given, at + place, context)?;
    }
    Ok(numbers)
}

const CALLS: &[(&str, Work)] = &[
    ("createShader", |this, given, context| {
        let kind = u(given, 0, context)?;
        let surface = surface(this)?;
        if !matches!(kind, glow::VERTEX_SHADER | glow::FRAGMENT_SHADER) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        // SAFETY: this only asks for a new name.
        let made = unsafe { surface.gl().create_shader(kind) }.ok();
        wrap(this, SHADER, made.map(|made| made.0), context)
    }),
    ("bindBuffer", |this, given, context| {
        let target = u(given, 0, context)?;
        let thing = given.get_or_undefined(1);
        with_name(this, thing, BUFFER, |surface, name| {
            note_use(thing);
            bind_buffer(surface, target, name);
            // SAFETY: the name is one that the driver gave out. So it is below.
            unsafe {
                surface
                    .gl()
                    .bind_buffer(target, name.map(glow::NativeBuffer))
            };
        })
    }),
    ("bindBufferBase", |this, given, context| {
        let (target, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let thing = given.get_or_undefined(2);
        with_name(this, thing, BUFFER, |surface, name| unsafe {
            note_use(thing);
            surface
                .gl()
                .bind_buffer_base(target, index, name.map(glow::NativeBuffer));
        })
    }),
    ("bindBufferRange", |this, given, context| {
        let (target, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let (start, size) = (i(given, 3, context)?, i(given, 4, context)?);
        let thing = given.get_or_undefined(2);
        with_name(this, thing, BUFFER, |surface, name| unsafe {
            note_use(thing);
            let buffer = name.map(glow::NativeBuffer);
            surface
                .gl()
                .bind_buffer_range(target, index, buffer, start, size);
        })
    }),
    ("bindTexture", |this, given, context| {
        let target = u(given, 0, context)?;
        let thing = given.get_or_undefined(1);
        with_name(this, thing, TEXTURE, |surface, name| unsafe {
            note_use(thing);
            surface
                .gl()
                .bind_texture(target, name.map(glow::NativeTexture));
        })
    }),
    ("bindSampler", |this, given, context| {
        let unit = u(given, 0, context)?;
        with_name(
            this,
            given.get_or_undefined(1),
            SAMPLER,
            |surface, name| unsafe {
                surface
                    .gl()
                    .bind_sampler(unit, name.map(glow::NativeSampler));
            },
        )
    }),
    ("samplerParameteri", |this, given, context| {
        let (what, value) = (u(given, 1, context)?, i(given, 2, context)?);
        with_one(
            this,
            given.get_or_undefined(0),
            SAMPLER,
            |surface, name| unsafe {
                surface
                    .gl()
                    .sampler_parameter_i32(glow::NativeSampler(name), what, value);
            },
        )
    }),
    ("bindFramebuffer", |this, given, context| {
        let target = u(given, 0, context)?;
        let thing = given.get_or_undefined(1);
        with_name(this, thing, FRAME, |surface, name| unsafe {
            note_use(thing);
            let frame = name
                .map(glow::NativeFramebuffer)
                .or(surface.driver.own_picture());
            surface.gl().bind_framebuffer(target, frame);
        })
    }),
    ("bindRenderbuffer", |this, given, context| {
        let target = u(given, 0, context)?;
        let thing = given.get_or_undefined(1);
        with_name(this, thing, RENDER, |surface, name| unsafe {
            note_use(thing);
            surface
                .gl()
                .bind_renderbuffer(target, name.map(glow::NativeRenderbuffer));
        })
    }),
    ("bindVertexArray", |this, given, _| {
        let thing = given.get_or_undefined(0);
        with_name(this, thing, VERTICES, |surface, name| unsafe {
            note_use(thing);
            surface.array_object.set(number(name));
            surface
                .gl()
                .bind_vertex_array(name.map(glow::NativeVertexArray));
        })
    }),
    ("renderbufferStorage", |this, given, context| {
        let format = u(given, 1, context)?;
        let [width, height] = whole_numbers(given, 2, context)?;
        store_render(this, None, format, width, height)
    }),
    ("renderbufferStorageMultisample", |this, given, context| {
        let (samples, format) = (i(given, 1, context)?, u(given, 2, context)?);
        let [width, height] = whole_numbers(given, 3, context)?;
        store_render(this, Some(samples), format, width, height)
    }),
    ("texStorage2D", |this, given, context| {
        let (target, levels) = (u(given, 0, context)?, i(given, 1, context)?);
        let format = u(given, 2, context)?;
        let [width, height] = whole_numbers(given, 3, context)?;
        let size = [width, height, 1];
        store(&*surface(this)?, target, levels, format, size, false);
        NOTHING
    }),
    ("texStorage3D", |this, given, context| {
        let (target, levels) = (u(given, 0, context)?, i(given, 1, context)?);
        let format = u(given, 2, context)?;
        let size = whole_numbers(given, 3, context)?;
        store(&*surface(this)?, target, levels, format, size, true);
        NOTHING
    }),
    ("framebufferTexture2D", |this, given, context| {
        let (target, part) = (u(given, 0, context)?, u(given, 1, context)?);
        let (kind, level) = (u(given, 2, context)?, i(given, 4, context)?);
        with_name(
            this,
            given.get_or_undefined(3),
            TEXTURE,
            |surface, name| unsafe {
                let texture = name.map(glow::NativeTexture);
                surface
                    .gl()
                    .framebuffer_texture_2d(target, part, kind, texture, level);
            },
        )
    }),
    ("framebufferTextureLayer", |this, given, context| {
        let (target, part) = (u(given, 0, context)?, u(given, 1, context)?);
        let (level, layer) = (i(given, 3, context)?, i(given, 4, context)?);
        with_name(
            this,
            given.get_or_undefined(2),
            TEXTURE,
            |surface, name| unsafe {
                let texture = name.map(glow::NativeTexture);
                surface
                    .gl()
                    .framebuffer_texture_layer(target, part, texture, level, layer);
            },
        )
    }),
    ("framebufferRenderbuffer", |this, given, context| {
        let (target, part, kind) = (
            u(given, 0, context)?,
            u(given, 1, context)?,
            u(given, 2, context)?,
        );
        with_name(
            this,
            given.get_or_undefined(3),
            RENDER,
            |surface, name| unsafe {
                let picture = name.map(glow::NativeRenderbuffer);
                surface
                    .gl()
                    .framebuffer_renderbuffer(target, part, kind, picture);
            },
        )
    }),
    ("checkFramebufferStatus", |this, given, context| {
        let target = u(given, 0, context)?;
        // SAFETY: this only asks.
        Ok(unsafe { surface(this)?.gl().check_framebuffer_status(target) }.into())
    }),
    ("blitFramebuffer", |this, given, context| {
        let mut at = [0; 8];
        for (index, place) in at.iter_mut().enumerate() {
            *place = i(given, index, context)?;
        }
        let (mask, filter) = (u(given, 8, context)?, u(given, 9, context)?);
        draw(this, false, 0, |gl| unsafe {
            let [a, b, c, d, e, f, g, h] = at;
            gl.blit_framebuffer(a, b, c, d, e, f, g, h, mask, filter);
        })
    }),
    // --- Data ---
    ("bufferData", |this, given, context| {
        let (target, usage) = (u(given, 0, context)?, u(given, 2, context)?);
        let source = given.get_or_undefined(1);
        let surface = surface(this)?;
        if let Some(size) = source.as_number() {
            if !(0.0..=f64::from(i32::MAX)).contains(&size) {
                surface.fail(glow::INVALID_VALUE);
                return NOTHING;
            }
            // Memory that was used before must not show up in a page.
            let empty = vec![0; size as usize];
            unsafe { surface.gl().buffer_data_u8_slice(target, &empty, usage) };
        } else if let Some(data) = bytes_part(given, 1, 3, context)? {
            unsafe { surface.gl().buffer_data_u8_slice(target, &data, usage) };
        } else {
            surface.fail(glow::INVALID_VALUE);
        }
        NOTHING
    }),
    ("bufferSubData", |this, given, context| {
        let (target, start) = (u(given, 0, context)?, i(given, 1, context)?);
        let data = bytes_part(given, 2, 3, context)?;
        let surface = surface(this)?;
        match data {
            Some(data) if start >= 0 => unsafe {
                surface.gl().buffer_sub_data_u8_slice(target, start, &data);
            },
            _ => surface.fail(glow::INVALID_VALUE),
        }
        NOTHING
    }),
    ("sendPicture", send_picture),
    ("sendImage", send_image),
    ("pixelStorei", |this, given, context| {
        let (name, value) = (u(given, 0, context)?, i(given, 1, context)?);
        let surface = surface(this)?;
        match name {
            FLIP => surface.flip.set(value != 0),
            PREMULTIPLY => surface.premultiply.set(value != 0),
            // Crust doesn't change colors, so there is nothing to turn off.
            0x9243 => {}
            // SAFETY: the sizes of pictures are worked out with these later.
            _ => unsafe { surface.gl().pixel_store_i32(name, value) },
        }
        NOTHING
    }),
    // read(x, y, width, height, format, kind, buffer, start, room) reads into an
    // `ArrayBuffer`. What isn't on the picture stays as it was.
    ("read", |this, given, context| {
        let [x, y, width, height] = whole_numbers(given, 0, context)?;
        let (format, kind) = (u(given, 4, context)?, u(given, 5, context)?);
        let target = given.get_or_undefined(6).as_object();
        let target = JsArrayBuffer::from_object(target.ok_or_else(|| wrong("No bytes"))?)?;
        let start = given.get_or_undefined(7).to_length(context)? as usize;
        let room = given.get_or_undefined(8).to_length(context)? as usize;
        let surface = surface(this)?;
        if width < 0 || height < 0 {
            surface.fail(glow::INVALID_VALUE);
            return NOTHING;
        }
        let pixel = pixel_size(format, kind);
        let place = pixel.and_then(|pixel| layout(surface.gl(), true, [width, height, 1], pixel));
        let mut all = target.data_mut();
        let data = all.as_mut().and_then(|all| all.get_mut(start..)).zip(place);
        let fitting = data.filter(|(data, place)| {
            place.needed <= data.len().min(room) && surface.pack_buffer.get() == 0
        });
        let Some((data, place)) = fitting else {
            surface.fail(glow::INVALID_OPERATION);
            return NOTHING;
        };
        surface.begin();
        surface.driver.reading(|gl, own| {
            // SAFETY: there is room for all that the driver writes.
            unsafe {
                let target = glow::PixelPackData::Slice(Some(&mut data[..place.needed]));
                gl.read_pixels(x, y, width, height, format, kind, target);
            }
            // The page's own picture has no alpha then.
            let opaque = own && !surface.driver.wishes.alpha;
            if opaque && (format, kind) == (glow::RGBA, glow::UNSIGNED_BYTE) {
                let (across, down) = surface.driver.size();
                let on = |from: i32, count: i32, most: u32| {
                    let most = i64::from(most);
                    let part = |at: i64| at.clamp(0, most) - i64::from(from);
                    let (from, to) = (i64::from(from), i64::from(from) + i64::from(count));
                    part(from) as usize..(part(to).max(part(from))) as usize
                };
                for row in on(y, height, down) {
                    for column in on(x, width, across) {
                        data[place.start + row * place.row + column * 4 + 3] = 255;
                    }
                }
            }
        });
        NOTHING
    }),
    // readInto(x, y, width, height, format, kind, offset) reads into a buffer.
    ("readInto", |this, given, context| {
        let [x, y, width, height] = whole_numbers(given, 0, context)?;
        let (format, kind) = (u(given, 4, context)?, u(given, 5, context)?);
        let offset = i(given, 6, context)?;
        let surface = surface(this)?;
        if surface.pack_buffer.get() == 0 {
            surface.fail(glow::INVALID_OPERATION);
            return NOTHING;
        }
        let Ok(offset) = u32::try_from(offset) else {
            surface.fail(glow::INVALID_VALUE);
            return NOTHING;
        };
        surface.begin();
        surface.driver.reading(|gl, _| {
            // SAFETY: a buffer is bound, and the driver checks where it ends.
            unsafe {
                let target = glow::PixelPackData::BufferOffset(offset);
                gl.read_pixels(x, y, width, height, format, kind, target);
            }
        });
        NOTHING
    }),
    // --- Vertices ---
    ("enableVertexAttribArray", |this, given, context| {
        let index = u(given, 0, context)?;
        let surface = surface(this)?;
        if index as usize >= MOST_ATTRIBUTES {
            surface.fail(glow::INVALID_VALUE);
            return NOTHING;
        }
        surface.vertices(|arrays| arrays.enabled |= 1 << index);
        // SAFETY: draw calls check that there is a buffer for it.
        unsafe { surface.gl().enable_vertex_attrib_array(index) };
        NOTHING
    }),
    ("disableVertexAttribArray", |this, given, context| {
        let index = u(given, 0, context)?;
        let surface = surface(this)?;
        if index as usize >= MOST_ATTRIBUTES {
            surface.fail(glow::INVALID_VALUE);
            return NOTHING;
        }
        surface.vertices(|arrays| arrays.enabled &= !(1 << index));
        unsafe { surface.gl().disable_vertex_attrib_array(index) };
        NOTHING
    }),
    ("vertexAttribPointer", |this, given, context| {
        let (index, size, kind) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            u(given, 2, context)?,
        );
        let (normal, stride) = (b(given, 3, context)?, i(given, 4, context)?);
        let offset = i(given, 5, context)?;
        let surface = surface(this)?;
        if point_to(&surface, index, offset) {
            // SAFETY: the offset is one into the buffer that is bound.
            unsafe {
                surface
                    .gl()
                    .vertex_attrib_pointer_f32(index, size, kind, normal, stride, offset)
            };
        }
        NOTHING
    }),
    ("vertexAttribIPointer", |this, given, context| {
        let (index, size, kind) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            u(given, 2, context)?,
        );
        let (stride, offset) = (i(given, 3, context)?, i(given, 4, context)?);
        let surface = surface(this)?;
        if point_to(&surface, index, offset) {
            // SAFETY: the offset is one into the buffer that is bound.
            unsafe {
                surface
                    .gl()
                    .vertex_attrib_pointer_i32(index, size, kind, stride, offset)
            };
        }
        NOTHING
    }),
    // --- Drawing ---
    ("clear", |this, given, context| {
        let mask = u(given, 0, context)?;
        let surface = surface(this)?;
        let gl = surface.gl();
        surface.begin();
        // SAFETY: this reads no memory of the page.
        unsafe { gl.clear(mask) };
        changed(this, &surface)?;
        NOTHING
    }),
    ("clearBufferfv", |this, given, context| {
        let (part, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let values = floats(given.get_or_undefined(2), context)?;
        let surface = surface(this)?;
        if values.len() < if part == glow::COLOR { 4 } else { 1 } {
            surface.fail(glow::INVALID_VALUE);
            return NOTHING;
        }
        let gl = surface.gl();
        surface.begin();
        // SAFETY: there are as many numbers as the driver reads.
        unsafe { gl.clear_buffer_f32_slice(part, index, &values) };
        changed(this, &surface)?;
        NOTHING
    }),
    ("colorMask", |this, given, context| {
        let mask = [
            b(given, 0, context)?,
            b(given, 1, context)?,
            b(given, 2, context)?,
            b(given, 3, context)?,
        ];
        let surface = surface(this)?;
        let (_, depth, stencil) = surface.masks.get();
        surface.masks.set((mask, depth, stencil));
        unsafe { surface.gl().color_mask(mask[0], mask[1], mask[2], mask[3]) };
        NOTHING
    }),
    ("depthMask", |this, given, _| {
        let mask = given.get_or_undefined(0).to_boolean();
        let surface = surface(this)?;
        let (colors, _, stencil) = surface.masks.get();
        surface.masks.set((colors, mask, stencil));
        unsafe { surface.gl().depth_mask(mask) };
        NOTHING
    }),
    ("stencilMaskSeparate", |this, given, context| {
        let (face, mask) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        if face != glow::BACK {
            let (colors, depth, _) = surface.masks.get();
            surface.masks.set((colors, depth, mask));
        }
        unsafe { surface.gl().stencil_mask_separate(face, mask) };
        NOTHING
    }),
    ("drawArrays", |this, given, context| {
        let (mode, first, count) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            i(given, 2, context)?,
        );
        // SAFETY: `draw` checks the buffers, and the driver where they end. So it is below.
        draw(this, false, first, |gl| unsafe {
            gl.draw_arrays(mode, first, count)
        })
    }),
    ("drawArraysInstanced", |this, given, context| {
        let (mode, first, count) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            i(given, 2, context)?,
        );
        let times = i(given, 3, context)?;
        draw(this, false, first, |gl| unsafe {
            gl.draw_arrays_instanced(mode, first, count, times)
        })
    }),
    ("drawElements", |this, given, context| {
        let (mode, count, kind) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            u(given, 2, context)?,
        );
        let offset = i(given, 3, context)?;
        draw(this, true, offset, |gl| unsafe {
            gl.draw_elements(mode, count, kind, offset)
        })
    }),
    ("drawElementsInstanced", |this, given, context| {
        let (mode, count, kind) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            u(given, 2, context)?,
        );
        let (offset, times) = (i(given, 3, context)?, i(given, 4, context)?);
        draw(this, true, offset, |gl| unsafe {
            gl.draw_elements_instanced(mode, count, kind, offset, times);
        })
    }),
    // drawBuffers and readBuffer, with the numbers that `webgl.js` made of them
    ("drawInto", |this, given, context| {
        let parts = natural(given.get_or_undefined(0), context)?;
        unsafe { surface(this)?.gl().draw_buffers(&parts) };
        NOTHING
    }),
    // --- Programs ---
    ("setSource", |this, given, context| {
        let text = text(given, 1, context)?;
        with_one(
            this,
            given.get_or_undefined(0),
            SHADER,
            |surface, name| unsafe {
                surface.gl().shader_source(glow::NativeShader(name), &text);
            },
        )
    }),
    ("compileShader", |this, given, _| {
        with_one(
            this,
            given.get_or_undefined(0),
            SHADER,
            |surface, name| unsafe {
                surface.gl().compile_shader(glow::NativeShader(name));
            },
        )
    }),
    ("getShaderInfoLog", |this, given, _| {
        with_one(
            this,
            given.get_or_undefined(0),
            SHADER,
            |surface, name| unsafe {
                JsString::from(surface.gl().get_shader_info_log(glow::NativeShader(name)))
            },
        )
    }),
    ("shaderWorks", |this, given, _| {
        with_one(
            this,
            given.get_or_undefined(0),
            SHADER,
            |surface, name| unsafe {
                surface
                    .gl()
                    .get_shader_compile_status(glow::NativeShader(name))
            },
        )
    }),
    ("pairShader", |this, given, _| {
        let surface = surface(this)?;
        let program = name(&surface, given.get_or_undefined(0), PROGRAM);
        let shader = name(&surface, given.get_or_undefined(1), SHADER);
        let attach = given.get_or_undefined(2).to_boolean();
        if let (Ok(Some(program)), Ok(Some(shader))) = (program, shader) {
            let (program, shader) = (glow::NativeProgram(program), glow::NativeShader(shader));
            unsafe {
                match attach {
                    true => surface.gl().attach_shader(program, shader),
                    false => surface.gl().detach_shader(program, shader),
                }
            }
        }
        NOTHING
    }),
    ("linkProgram", |this, given, _| {
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                *surface.links.borrow_mut().entry(name.get()).or_default() += 1;
                surface.gl().link_program(glow::NativeProgram(name));
            },
        )
    }),
    ("validateProgram", |this, given, _| {
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                surface.gl().validate_program(glow::NativeProgram(name));
            },
        )
    }),
    ("useProgram", |this, given, _| {
        with_name(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                let program = name.map(glow::NativeProgram);
                if program.is_some_and(|program| !surface.gl().get_program_link_status(program)) {
                    surface.fail(glow::INVALID_OPERATION);
                    return;
                }
                surface.program.set(number(name));
                surface.gl().use_program(program);
            },
        )
    }),
    ("getProgramInfoLog", |this, given, _| {
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                JsString::from(surface.gl().get_program_info_log(glow::NativeProgram(name)))
            },
        )
    }),
    ("programNumber", |this, given, context| {
        let what = u(given, 1, context)?;
        if !PROGRAM_NUMBERS.contains(&what) {
            surface(this)?.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                surface
                    .gl()
                    .get_program_parameter_i32(glow::NativeProgram(name), what)
            },
        )
    }),
    ("bindAttribLocation", |this, given, context| {
        let (index, text) = (u(given, 1, context)?, text(given, 2, context)?);
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                if !good_name(surface, &text) {
                    return;
                }
                if reserved(&text) {
                    surface.fail(glow::INVALID_OPERATION);
                    return;
                }
                surface
                    .gl()
                    .bind_attrib_location(glow::NativeProgram(name), index, &text);
            },
        )
    }),
    ("getAttribLocation", |this, given, context| {
        let text = text(given, 1, context)?;
        let found = with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                if !good_name(surface, &text) || reserved(&text) {
                    return -1;
                }
                let found = surface
                    .gl()
                    .get_attrib_location(glow::NativeProgram(name), &text);
                found.map_or(-1, |found| found as i32)
            },
        )?;
        Ok(if found.is_null() { (-1).into() } else { found })
    }),
    ("getUniformLocation", |this, given, context| {
        let text = text(given, 1, context)?;
        let owner = surface(this)?;
        let Ok(Some(program)) = name(&owner, given.get_or_undefined(0), PROGRAM) else {
            return Ok(JsValue::null());
        };
        if !good_name(&owner, &text) || reserved(&text) {
            return Ok(JsValue::null());
        }
        // SAFETY: the program is one of the driver.
        let place = unsafe {
            owner
                .gl()
                .get_uniform_location(glow::NativeProgram(program), &text)
        };
        let Some(place) = place else {
            return Ok(JsValue::null());
        };
        let kinds = drawing(this, |drawing| drawing.kinds.clone())?;
        let proto = kinds.get(js_string!("place"), context)?.as_object();
        let program = (program.get(), owner.link_of(program.get()));
        let place = Place {
            owner,
            place,
            program,
        };
        Ok(JsObject::from_proto_and_data(proto, place).into())
    }),
    ("activeAttribute", |this, given, context| {
        let index = u(given, 1, context)?;
        let mut found = None;
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                let program = glow::NativeProgram(name);
                found = within(surface, program, glow::ACTIVE_ATTRIBUTES, index)
                    .then(|| surface.gl().get_active_attribute(program, index))
                    .flatten();
            },
        )?;
        Ok(found.map_or_else(JsValue::null, |found| {
            information(found.size, found.atype, &found.name, context)
        }))
    }),
    ("activeUniform", |this, given, context| {
        let index = u(given, 1, context)?;
        let mut found = None;
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                let program = glow::NativeProgram(name);
                found = within(surface, program, glow::ACTIVE_UNIFORMS, index)
                    .then(|| surface.gl().get_active_uniform(program, index))
                    .flatten();
            },
        )?;
        Ok(found.map_or_else(JsValue::null, |found| {
            information(found.size, found.utype, &found.name, context)
        }))
    }),
    ("getUniformBlockIndex", |this, given, context| {
        let text = text(given, 1, context)?;
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                if !good_name(surface, &text) {
                    return glow::INVALID_INDEX;
                }
                let found = surface
                    .gl()
                    .get_uniform_block_index(glow::NativeProgram(name), &text);
                found.unwrap_or(glow::INVALID_INDEX)
            },
        )
    }),
    ("uniformBlockBinding", |this, given, context| {
        let (index, binding) = (u(given, 1, context)?, u(given, 2, context)?);
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                surface
                    .gl()
                    .uniform_block_binding(glow::NativeProgram(name), index, binding);
            },
        )
    }),
    // --- Questions ---
    ("getError", |this, _, _| {
        let surface = surface(this)?;
        let own = surface.error.replace(glow::NO_ERROR);
        // SAFETY: this only asks.
        let error = if own == glow::NO_ERROR {
            unsafe { surface.gl().get_error() }
        } else {
            own
        };
        Ok(error.into())
    }),
    ("isEnabled", |this, given, context| {
        let what = u(given, 0, context)?;
        Ok(unsafe { surface(this)?.gl().is_enabled(what) }.into())
    }),
    // texNumber(target, what, whether it's a fraction)
    ("texNumber", |this, given, context| {
        let (target, what) = (u(given, 0, context)?, u(given, 1, context)?);
        let fraction = b(given, 2, context)?;
        let surface = surface(this)?;
        if !TEXTURE_NUMBERS.contains(&what) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        let gl = surface.gl();
        // SAFETY: each of these has one answer.
        Ok(match fraction {
            true => f64::from(unsafe { gl.get_tex_parameter_f32(target, what) }).into(),
            false => unsafe { gl.get_tex_parameter_i32(target, what) }.into(),
        })
    }),
    // numbers(what, how many, whether they are whole): `webgl.js` knows what comes
    // in which form.
    ("numbers", |this, given, context| {
        let (what, count) = (
            u(given, 0, context)?,
            i(given, 1, context)?.clamp(1, 4) as usize,
        );
        let whole = b(given, 2, context)?;
        let surface = surface(this)?;
        // These can be longer than any room there is.
        if LISTS.contains(&what) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        // Room for the longest answers, whatever the driver thinks of the question.
        let values: Vec<JsValue> = if whole {
            let mut values = [0; 64];
            unsafe { surface.gl().get_parameter_i64_slice(what, &mut values) };
            values[..count]
                .iter()
                .map(|value| JsValue::from(*value as f64))
                .collect()
        } else {
            let mut values = [0.0; 64];
            unsafe { surface.gl().get_parameter_f32_slice(what, &mut values) };
            values[..count]
                .iter()
                .map(|value| JsValue::from(f64::from(*value)))
                .collect()
        };
        Ok(JsArray::from_iter(values, context).into())
    }),
    ("has", |this, given, context| {
        let name = text(given, 0, context)?;
        Ok(surface(this)?
            .gl()
            .supported_extensions()
            .contains(&name)
            .into())
    }),
    // bound(what to ask the driver, kind of thing)
    ("bound", |this, given, context| {
        let (what, kind) = (u(given, 0, context)?, u(given, 1, context)?);
        let name = unsafe { surface(this)?.gl().get_parameter_i32(what) };
        known(this, kind, name)
    }),
    ("size", |this, _, context| {
        let (width, height) = surface(this)?.driver.size();
        Ok(JsArray::from_iter([width.into(), height.into()], context).into())
    }),
    ("resize", |this, given, context| {
        let (width, height) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        surface.driver.resize(width, height);
        surface.driver.wipe(surface.masks.get());
        surface.showed.set(false);
        changed(this, &surface)?;
        NOTHING
    }),
    // --- Copies from what is drawn ---
    ("copyTexImage2D", |this, given, context| {
        let (target, level, format) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            u(given, 2, context)?,
        );
        let [x, y, width, height, border] = whole_numbers(given, 3, context)?;
        let surface = surface(this)?;
        surface.begin();
        surface.driver.reading(|gl, _| unsafe {
            gl.copy_tex_image_2d(target, level, format, x, y, width, height, border);
        });
        NOTHING
    }),
    ("copyTexSubImage2D", |this, given, context| {
        let target = u(given, 0, context)?;
        let [level, left, top, x, y, width, height] = whole_numbers(given, 1, context)?;
        let surface = surface(this)?;
        surface.begin();
        surface.driver.reading(|gl, _| unsafe {
            gl.copy_tex_sub_image_2d(target, level, left, top, x, y, width, height);
        });
        NOTHING
    }),
    ("copyTexSubImage3D", |this, given, context| {
        let target = u(given, 0, context)?;
        let [level, left, top, layer, x, y, width, height] = whole_numbers(given, 1, context)?;
        let surface = surface(this)?;
        surface.begin();
        surface.driver.reading(|gl, _| unsafe {
            gl.copy_tex_sub_image_3d(target, level, left, top, layer, x, y, width, height);
        });
        NOTHING
    }),
    // --- More questions ---
    // fail(error): for checks that `webgl.js` makes itself.
    ("fail", |this, given, context| {
        let error = u(given, 0, context)?;
        surface(this)?.fail(error);
        NOTHING
    }),
    // thing(kind, name): what scripts know by the driver's name.
    ("thing", |this, given, context| {
        let (kind, name) = (u(given, 0, context)?, i(given, 1, context)?);
        known(this, kind, name)
    }),
    ("bufferNumber", |this, given, context| {
        let (target, what) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        if !matches!(what, glow::BUFFER_SIZE | glow::BUFFER_USAGE) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        // SAFETY: each of these has one answer.
        Ok(unsafe { surface.gl().get_buffer_parameter_i32(target, what) }.into())
    }),
    ("renderNumber", |this, given, context| {
        let (target, what) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        if !(glow::RENDERBUFFER_WIDTH..=glow::RENDERBUFFER_STENCIL_SIZE).contains(&what)
            && what != glow::RENDERBUFFER_SAMPLES
        {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        // SAFETY: each of these has one answer.
        Ok(unsafe { surface.gl().get_renderbuffer_parameter_i32(target, what) }.into())
    }),
    ("frameNumber", |this, given, context| {
        let (target, part, what) = (
            u(given, 0, context)?,
            u(given, 1, context)?,
            u(given, 2, context)?,
        );
        let surface = surface(this)?;
        if !FRAME_NUMBERS.contains(&what) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        let gl = surface.gl();
        // SAFETY: each of these has one answer.
        let found = unsafe { gl.get_framebuffer_attachment_parameter_i32(target, part, what) };
        Ok(found.into())
    }),
    // vertexNumbers(index, what): four numbers, of which the first is the answer for
    // all but the current value.
    ("vertexNumbers", |this, given, context| {
        let (index, what) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        if index as usize >= MOST_ATTRIBUTES {
            surface.fail(glow::INVALID_VALUE);
            return Ok(JsValue::null());
        }
        let mut values = [0.0; 4];
        // SAFETY: there is room for the longest answer.
        unsafe {
            surface
                .gl()
                .get_vertex_attrib_parameter_f32_slice(index, what, &mut values)
        };
        let values = values.map(|value| JsValue::from(f64::from(value)));
        Ok(JsArray::from_iter(values, context).into())
    }),
    ("getVertexAttribOffset", |this, given, context| {
        let (index, what) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        if what != glow::VERTEX_ATTRIB_ARRAY_POINTER || index as usize >= MOST_ATTRIBUTES {
            let bad_index = index as usize >= MOST_ATTRIBUTES;
            surface.fail(if bad_index {
                glow::INVALID_VALUE
            } else {
                glow::INVALID_ENUM
            });
            return Ok(0.into());
        }
        let arrays = surface.arrays.borrow();
        let own = arrays.get(&surface.array_object.get());
        Ok(own.map_or(0, |own| own.offsets[index as usize]).into())
    }),
    ("samplerParameterf", |this, given, context| {
        let (what, value) = (u(given, 1, context)?, f(given, 2, context)?);
        with_one(
            this,
            given.get_or_undefined(0),
            SAMPLER,
            |surface, name| unsafe {
                surface
                    .gl()
                    .sampler_parameter_f32(glow::NativeSampler(name), what, value);
            },
        )
    }),
    // samplerNumber(sampler, what, whether it's a fraction)
    ("samplerNumber", |this, given, context| {
        let (what, fraction) = (u(given, 1, context)?, b(given, 2, context)?);
        if !TEXTURE_NUMBERS.contains(&what) {
            surface(this)?.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        with_one(
            this,
            given.get_or_undefined(0),
            SAMPLER,
            |surface, name| unsafe {
                let (gl, sampler) = (surface.gl(), glow::NativeSampler(name));
                match fraction {
                    true => f64::from(gl.get_sampler_parameter_f32(sampler, what)),
                    false => f64::from(gl.get_sampler_parameter_i32(sampler, what)),
                }
            },
        )
    }),
    // uniformNumbers(program, place, how many, 0 for fractions, 1 for whole numbers
    // and 2 for natural ones)
    ("uniformNumbers", |this, given, context| {
        let count = i(given, 2, context)?.clamp(1, 16) as usize;
        let kind = u(given, 3, context)?;
        let owner = surface(this)?;
        let Ok(Some(program)) = name(&owner, given.get_or_undefined(0), PROGRAM) else {
            return Ok(JsValue::null());
        };
        let Some(place) = place(&owner, given.get_or_undefined(1), program.get())? else {
            return Ok(JsValue::null());
        };
        let (gl, program) = (owner.gl(), glow::NativeProgram(program));
        // SAFETY: there is room for the largest uniform, a 4 by 4 matrix.
        let values: Vec<JsValue> = unsafe {
            match kind {
                1 => {
                    let mut values = [0; 16];
                    gl.get_uniform_i32(program, &place, &mut values);
                    values[..count].iter().map(|&value| value.into()).collect()
                }
                2 => {
                    let mut values = [0; 16];
                    gl.get_uniform_u32(program, &place, &mut values);
                    values[..count].iter().map(|&value| value.into()).collect()
                }
                _ => {
                    let mut values = [0.0; 16];
                    gl.get_uniform_f32(program, &place, &mut values);
                    let value = |value: &f32| f64::from(*value).into();
                    values[..count].iter().map(value).collect()
                }
            }
        };
        Ok(JsArray::from_iter(values, context).into())
    }),
    ("getFragDataLocation", |this, given, context| {
        let text = text(given, 1, context)?;
        let found = with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                if !good_name(surface, &text) || reserved(&text) {
                    return -1;
                }
                surface
                    .gl()
                    .get_frag_data_location(glow::NativeProgram(name), &text)
            },
        )?;
        Ok(if found.is_null() { (-1).into() } else { found })
    }),
    ("clearBufferiv", |this, given, context| {
        let (part, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let values = whole(given.get_or_undefined(2), context)?;
        let surface = surface(this)?;
        if values.len() < if part == glow::COLOR { 4 } else { 1 } {
            surface.fail(glow::INVALID_VALUE);
            return NOTHING;
        }
        let gl = surface.gl();
        surface.begin();
        // SAFETY: there are as many numbers as the driver reads.
        unsafe { gl.clear_buffer_i32_slice(part, index, &values) };
        changed(this, &surface)?;
        NOTHING
    }),
    ("clearBufferuiv", |this, given, context| {
        let (part, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let values = natural(given.get_or_undefined(2), context)?;
        let surface = surface(this)?;
        if values.len() < 4 {
            surface.fail(glow::INVALID_VALUE);
            return NOTHING;
        }
        let gl = surface.gl();
        surface.begin();
        // SAFETY: there are as many numbers as the driver reads.
        unsafe { gl.clear_buffer_u32_slice(part, index, &values) };
        changed(this, &surface)?;
        NOTHING
    }),
    ("clearBufferfi", |this, given, context| {
        let (part, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let (depth, stencil) = (f(given, 2, context)?, i(given, 3, context)?);
        let surface = surface(this)?;
        let gl = surface.gl();
        surface.begin();
        // SAFETY: this reads no memory of the page.
        unsafe { gl.clear_buffer_depth_stencil(part, index, depth, stencil) };
        changed(this, &surface)?;
        NOTHING
    }),
    // bufferBytes(target, start, length): a part of a buffer, for getBufferSubData.
    ("bufferBytes", |this, given, context| {
        let target = u(given, 0, context)?;
        let (start, length) = (i(given, 1, context)?, i(given, 2, context)?);
        let surface = surface(this)?;
        let Some(binding) = binding_of(target) else {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        };
        let gl = surface.gl();
        // SAFETY: these only ask.
        let (bound, size) = unsafe {
            let bound = gl.get_parameter_i32(binding);
            (
                bound,
                gl.get_buffer_parameter_i32(target, glow::BUFFER_SIZE),
            )
        };
        if bound == 0 {
            surface.fail(glow::INVALID_OPERATION);
            return Ok(JsValue::null());
        }
        let end = start.checked_add(length);
        if start < 0 || length < 0 || end.is_none_or(|end| end > size) {
            surface.fail(glow::INVALID_VALUE);
            return Ok(JsValue::null());
        }
        if length == 0 {
            return buffer(&[], context);
        }
        // SAFETY: the part is inside the buffer, and the driver gives as many bytes.
        let data = unsafe {
            let at = gl.map_buffer_range(target, start, length, glow::MAP_READ_BIT);
            (!at.is_null()).then(|| {
                let data = std::slice::from_raw_parts(at, length as usize).to_vec();
                gl.unmap_buffer(target);
                data
            })
        };
        match data {
            Some(data) => buffer(&data, context),
            None => {
                surface.keep_errors();
                Ok(JsValue::null())
            }
        }
    }),
    // invalidate(target, attachments, x, y, width, height): a part, if there is a size.
    ("invalidate", |this, given, context| {
        let target = u(given, 0, context)?;
        let parts = natural(given.get_or_undefined(1), context)?;
        let surface = surface(this)?;
        let gl = surface.gl();
        if given.len() > 2 {
            let [x, y, width, height] = whole_numbers(given, 2, context)?;
            unsafe { gl.invalidate_sub_framebuffer(target, &parts, x, y, width, height) };
        } else {
            unsafe { gl.invalidate_framebuffer(target, &parts) };
        }
        NOTHING
    }),
    // formatNumbers(target, internal format, what): how many samples a picture may have.
    ("formatNumbers", |this, given, context| {
        let (target, format, what) = (
            u(given, 0, context)?,
            u(given, 1, context)?,
            u(given, 2, context)?,
        );
        let surface = surface(this)?;
        if what != glow::SAMPLES {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        let gl = surface.gl();
        let mut count = [0];
        let counted = glow::NUM_SAMPLE_COUNTS;
        // SAFETY: the driver writes as many numbers as there is room for.
        unsafe { gl.get_internal_format_i32_slice(target, format, counted, &mut count) };
        let mut values = vec![0; usize::try_from(count[0]).unwrap_or(0).min(64)];
        if !values.is_empty() {
            unsafe { gl.get_internal_format_i32_slice(target, format, what, &mut values) };
        }
        let values = values.into_iter().map(JsValue::from);
        Ok(JsArray::from_iter(values, context).into())
    }),
    // precision(kind of shader, kind of number): its range and precision.
    ("precision", |this, given, context| {
        let (shader, kind) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        let shader_is = matches!(shader, glow::VERTEX_SHADER | glow::FRAGMENT_SHADER);
        if !shader_is || !(glow::LOW_FLOAT..=glow::HIGH_INT).contains(&kind) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        // SAFETY: both kinds were checked.
        let found = unsafe { surface.gl().get_shader_precision_format(shader, kind) };
        Ok(found.map_or_else(JsValue::null, |found| {
            let numbers = [found.range_min, found.range_max, found.precision];
            JsArray::from_iter(numbers.map(JsValue::from), context).into()
        }))
    }),
    // indexed(what, index): what is bound at a place of a target, and where.
    ("indexed", |this, given, context| {
        let (what, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let surface = surface(this)?;
        if !INDEXED.contains(&what) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        // SAFETY: each of these has one answer.
        let found = unsafe { surface.gl().get_parameter_indexed_i64(what, index) };
        Ok((found as f64).into())
    }),
    // blockNumbers(program, block, what)
    ("blockNumbers", |this, given, context| {
        let (index, what) = (u(given, 1, context)?, u(given, 2, context)?);
        let Some((surface, program)) = program_of(this, given.get_or_undefined(0))? else {
            return Ok(JsValue::null());
        };
        if !within(&surface, program, glow::ACTIVE_UNIFORM_BLOCKS, index) {
            return Ok(JsValue::null());
        }
        let gl = surface.gl();
        let one = |what| unsafe { gl.get_active_uniform_block_parameter_i32(program, index, what) };
        Ok(match what {
            glow::UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES => {
                let count = one(glow::UNIFORM_BLOCK_ACTIVE_UNIFORMS);
                let mut found = vec![0; usize::try_from(count).unwrap_or(0).min(1 << 16)];
                // SAFETY: there is room for all of them.
                unsafe {
                    gl.get_active_uniform_block_parameter_i32_slice(
                        program, index, what, &mut found,
                    )
                };
                JsArray::from_iter(found.into_iter().map(JsValue::from), context).into()
            }
            glow::UNIFORM_BLOCK_BINDING
            | glow::UNIFORM_BLOCK_DATA_SIZE
            | glow::UNIFORM_BLOCK_ACTIVE_UNIFORMS
            | glow::UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER
            | glow::UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER => one(what).into(),
            _ => {
                surface.fail(glow::INVALID_ENUM);
                JsValue::null()
            }
        })
    }),
    ("getActiveUniformBlockName", |this, given, context| {
        let index = u(given, 1, context)?;
        let Some((surface, program)) = program_of(this, given.get_or_undefined(0))? else {
            return Ok(JsValue::null());
        };
        if !within(&surface, program, glow::ACTIVE_UNIFORM_BLOCKS, index) {
            return Ok(JsValue::null());
        }
        // The driver's way of asking clears errors.
        surface.keep_errors();
        // SAFETY: the block is there.
        let found = unsafe { surface.gl().get_active_uniform_block_name(program, index) };
        Ok(JsString::from(found).into())
    }),
    // uniformIndices(program, names)
    ("uniformIndices", |this, given, context| {
        let names = list(given.get_or_undefined(1), context, |value, context| {
            Ok(value.to_string(context)?.to_std_string_lossy())
        })?;
        let Some((surface, program)) = program_of(this, given.get_or_undefined(0))? else {
            return Ok(JsValue::null());
        };
        if !names.iter().all(|name| good_name(&surface, name)) {
            return Ok(JsValue::null());
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        // SAFETY: the names have no zero in them.
        let found = unsafe { surface.gl().get_uniform_indices(program, &names) };
        let found = found
            .into_iter()
            .map(|index| JsValue::from(index.unwrap_or(glow::INVALID_INDEX)));
        Ok(JsArray::from_iter(found, context).into())
    }),
    // uniformsNumbers(program, indices, what)
    ("uniformsNumbers", |this, given, context| {
        let indices = natural(given.get_or_undefined(1), context)?;
        let what = u(given, 2, context)?;
        let Some((surface, program)) = program_of(this, given.get_or_undefined(0))? else {
            return Ok(JsValue::null());
        };
        if !(glow::UNIFORM_TYPE..=glow::UNIFORM_IS_ROW_MAJOR).contains(&what) {
            surface.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        let known = |index: &u32| within(&surface, program, glow::ACTIVE_UNIFORMS, *index);
        if !indices.iter().all(known) {
            return Ok(JsValue::null());
        }
        // SAFETY: the driver gets as many numbers as there are.
        let found = unsafe {
            surface
                .gl()
                .get_active_uniforms_parameter(program, &indices, what)
        };
        Ok(JsArray::from_iter(found.into_iter().map(JsValue::from), context).into())
    }),
    // feedbackVaryings(program, names, how they are written)
    ("transformFeedbackVaryings", |this, given, context| {
        let names = list(given.get_or_undefined(1), context, |value, context| {
            Ok(value.to_string(context)?.to_std_string_lossy())
        })?;
        let mode = u(given, 2, context)?;
        let Some((surface, program)) = program_of(this, given.get_or_undefined(0))? else {
            return NOTHING;
        };
        if !names.iter().all(|name| good_name(&surface, name)) {
            return NOTHING;
        }
        if !matches!(mode, glow::INTERLEAVED_ATTRIBS | glow::SEPARATE_ATTRIBS) {
            surface.fail(glow::INVALID_ENUM);
            return NOTHING;
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        // SAFETY: the names have no zero in them.
        unsafe {
            surface
                .gl()
                .transform_feedback_varyings(program, &names, mode)
        };
        NOTHING
    }),
    ("feedbackVarying", |this, given, context| {
        let index = u(given, 1, context)?;
        let Some((surface, program)) = program_of(this, given.get_or_undefined(0))? else {
            return Ok(JsValue::null());
        };
        let varyings = glow::TRANSFORM_FEEDBACK_VARYINGS;
        if !within(&surface, program, varyings, index) {
            return Ok(JsValue::null());
        }
        // SAFETY: the varying is there.
        let found = unsafe { surface.gl().get_transform_feedback_varying(program, index) };
        Ok(found.map_or_else(JsValue::null, |found| {
            information(found.size, found.tftype, &found.name, context)
        }))
    }),
    ("bindTransformFeedback", |this, given, context| {
        let target = u(given, 0, context)?;
        let thing = given.get_or_undefined(1);
        with_name(this, thing, FEEDBACK, |surface, name| unsafe {
            note_use(thing);
            let feedback = name.map(glow::NativeTransformFeedback);
            surface.gl().bind_transform_feedback(target, feedback);
        })
    }),
    ("beginQuery", |this, given, context| {
        let target = u(given, 0, context)?;
        let thing = given.get_or_undefined(1);
        with_one(this, thing, QUERY, |surface, name| unsafe {
            note_use(thing);
            surface.gl().begin_query(target, glow::NativeQuery(name));
        })
    }),
    // queryNumber(query, what)
    ("queryNumber", |this, given, context| {
        let what = u(given, 1, context)?;
        if !matches!(what, glow::QUERY_RESULT | glow::QUERY_RESULT_AVAILABLE) {
            surface(this)?.fail(glow::INVALID_ENUM);
            return Ok(JsValue::null());
        }
        with_one(
            this,
            given.get_or_undefined(0),
            QUERY,
            |surface, name| unsafe {
                surface
                    .gl()
                    .get_query_parameter_u32(glow::NativeQuery(name), what)
            },
        )
    }),
];

/// `make(prototype, prototypes of things, canvas, whether it's WebGL 2, width, height,
/// alpha, depth, stencil, antialias, premultiplied alpha, preserve the drawing buffer)`
pub fn make(_: &JsValue, given: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let object = |at: usize| {
        given
            .get_or_undefined(at)
            .as_object()
            .ok_or_else(|| wrong("Illegal value"))
    };
    let (proto, kinds, canvas) = (object(0)?, object(1)?, object(2)?);
    let (width, height) = (u(given, 4, context)?, u(given, 5, context)?);
    let flag = |at: usize| given.get_or_undefined(at).to_boolean();
    let wishes = Wishes {
        alpha: flag(6),
        depth: flag(7),
        stencil: flag(8),
        smooth: flag(9),
        premultiplied: flag(10),
    };
    let Some(driver) = Driver::new(width, height, wishes) else {
        return Ok(JsValue::null());
    };
    let surface = Rc::new(Surface {
        driver,
        second: flag(3),
        keep: flag(11),
        drawn: Cell::new(true),
        showed: Cell::new(false),
        error: Cell::new(glow::NO_ERROR),
        arrays: RefCell::default(),
        array_object: Cell::new(0),
        array_buffer: Cell::new(0),
        unpack_buffer: Cell::new(0),
        pack_buffer: Cell::new(0),
        flip: Cell::new(false),
        premultiply: Cell::new(false),
        masks: Cell::new(([true; 4], true, u32::MAX)),
        program: Cell::new(0),
        links: RefCell::default(),
    });
    {
        let sheet = canvas
            .downcast_ref::<Canvas>()
            .ok_or_else(|| wrong("This is no canvas"))?;
        surface.driver.wipe(surface.masks.get());
        let source = Rc::downgrade(&surface);
        sheet.sheet.borrow_mut().feed = Some(Box::new(move |shows| source.upgrade()?.news(shows)));
    }
    let drawing = Drawing {
        surface,
        canvas,
        kinds,
        things: GcRefCell::default(),
    };
    Ok(JsObject::from_proto_and_data(proto, drawing).into())
}

/// All functions for the prototypes of contexts.
pub fn all() -> impl Iterator<Item = (&'static str, Work)> {
    let sets: [&[(&str, Work)]; 5] = [&PLAIN, &THINGS, &UNIFORMS, &MATRICES, CALLS];
    sets.into_iter().flatten().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats() {
        assert_eq!(half(0), 0);
        assert_eq!(half(255), 0x3C00);
        // A bit more than a half.
        assert_eq!(half(128), 0x3804);
    }

    #[test]
    fn colors_in_other_forms() {
        let pixel = [255, 128, 0, 64];
        let as_is = |format, kind| packed(&pixel, format, kind);
        let byte = glow::UNSIGNED_BYTE;
        assert_eq!(as_is(glow::RGB, byte), Some(vec![255, 128, 0]));
        assert_eq!(as_is(glow::LUMINANCE_ALPHA, byte), Some(vec![255, 64]));
        assert_eq!(as_is(glow::ALPHA, byte), Some(vec![64]));
        let short = as_is(glow::RGB, glow::UNSIGNED_SHORT_5_6_5);
        assert_eq!(short, Some(0xFC00_u16.to_le_bytes().to_vec()));
        assert_eq!(as_is(glow::DEPTH_COMPONENT, byte), None);
    }

    #[test]
    fn colors_times_alpha() {
        let mut pixels = [255, 100, 0, 128, 10, 20, 30, 0];
        multiply(&mut pixels, glow::RGBA);
        assert_eq!(pixels, [128, 50, 0, 128, 0, 0, 0, 0]);
    }
}
