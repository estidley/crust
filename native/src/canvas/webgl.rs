//! The functions of WebGL that scripts call. `web/webgl.js` has the rest.
//!
//! Calls go to the graphics driver as they are, after checks that they can't
//! make it read or write memory that isn't the page's.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;

use boa_engine::object::JsObject;
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsFloat32Array, JsTypedArray};
use boa_engine::{
    Context, Finalize, JsArgs, JsData, JsResult, JsString, JsValue, Trace, js_string,
};
use boa_gc::GcRefCell;
use glow::HasContext;

use super::driver::{Driver, Wishes};
use super::{Canvas, NOTHING, Work, buffer, wrong};

const MOST_ATTRIBUTES: usize = 32;
const FLIP: u32 = 0x9240;
const PREMULTIPLY: u32 = 0x9241;

/// Where the vertices of a vertex array object come from.
#[derive(Clone, Copy, Default)]
struct Arrays {
    enabled: u32,
    sources: [u32; MOST_ATTRIBUTES],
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
    masks: Cell<([bool; 4], bool, u32)>,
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
}

#[derive(Trace, Finalize, JsData)]
struct Place {
    #[unsafe_ignore_trace]
    owner: Rc<Surface>,
    #[unsafe_ignore_trace]
    place: glow::UniformLocation,
}

const BUFFER: u32 = 0;
const TEXTURE: u32 = 1;
const FRAME: u32 = 2;
const RENDER: u32 = 3;
const PROGRAM: u32 = 4;
const SHADER: u32 = 5;
const VERTICES: u32 = 6;
const SAMPLER: u32 = 7;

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
            let (colors, depth, stencil) = self.masks.get();
            self.driver.wipe(colors, depth, stencil);
        }
    }

    /// Whether everything that a draw call reads is in a buffer.
    fn can_draw(&self, with_elements: bool) -> bool {
        let arrays = self.arrays.borrow();
        let own = arrays
            .get(&self.array_object.get())
            .copied()
            .unwrap_or_default();
        let given =
            (0..MOST_ATTRIBUTES).all(|at| own.enabled & 1 << at == 0 || own.sources[at] != 0);
        let good = given && (!with_elements || own.elements != 0);
        if !good {
            self.fail(glow::INVALID_OPERATION);
        }
        good
    }

    /// The new picture, if there is one.
    pub fn news(&self) -> Option<(Vec<u8>, u32, u32)> {
        if !self.drawn.replace(false) {
            return None;
        }
        self.showed.set(true);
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
    let is_plain = value
        .as_object()
        .is_some_and(|object| JsFloat32Array::from_object(object).is_ok());
    if let Some(bytes) = is_plain
        .then(|| bytes(value, context))
        .transpose()?
        .flatten()
    {
        let number = |part: &[u8]| f32::from_le_bytes([part[0], part[1], part[2], part[3]]);
        return Ok(bytes.chunks_exact(4).map(number).collect());
    }
    list(value, context, |value, context| {
        Ok(value.to_number(context)? as f32)
    })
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

/// How many bytes the driver reads or writes for a picture, with its current way
/// of laying out rows.
fn picture_size(gl: &glow::Context, packs: bool, size: [i32; 3], pixel: usize) -> Option<usize> {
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
    let (image_height, skip_images) = match packs {
        true => (0, 0),
        false => (
            ask(glow::UNPACK_IMAGE_HEIGHT)?,
            ask(glow::UNPACK_SKIP_IMAGES)?,
        ),
    };
    let [width, height, depth] = size.map(|length| usize::try_from(length).ok());
    let (width, height, depth) = (width?, height?, depth?);
    if width == 0 || height == 0 || depth == 0 {
        return Some(0);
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
    let before = rows.checked_mul(skip_images.checked_add(depth - 1)?)?;
    let before = before.checked_add(skip_rows?)?.checked_add(height - 1)?;
    let last = skip_pixels?.checked_add(width)?.checked_mul(pixel)?;
    before.checked_mul(row)?.checked_add(last)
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

/// Turns rows around and multiplies colors by their alpha, if the page wants that.
fn arranged(
    surface: &Surface,
    mut data: Vec<u8>,
    size: [i32; 3],
    format: u32,
    kind: u32,
) -> Vec<u8> {
    if surface.premultiply.get()
        && kind == glow::UNSIGNED_BYTE
        && matches!(format, glow::RGBA | glow::LUMINANCE_ALPHA)
    {
        let parts = if format == glow::RGBA { 4 } else { 2 };
        for pixel in data.chunks_exact_mut(parts) {
            let alpha = u32::from(pixel[parts - 1]);
            for part in &mut pixel[..parts - 1] {
                *part = ((u32::from(*part) * alpha + 127) / 255) as u8;
            }
        }
    }
    let height = usize::try_from(size[1]).unwrap_or(0);
    if surface.flip.get() && height > 1 && size[2] == 1 {
        let pixel = pixel_size(format, kind).unwrap_or(1);
        let last = size[0] as usize * pixel;
        // The last row can be without the bytes that fill it up.
        let row = (data.len() - last) / (height - 1);
        data.resize(row * height, 0);
        let turned: Vec<u8> = data.chunks_exact(row).rev().flatten().copied().collect();
        data = turned;
    }
    data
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
    let needed = picture_size(gl, false, size, pixel);
    let fits = needed.is_some_and(|needed| data.as_ref().is_none_or(|data| data.len() >= needed));
    let needs_data = is_part && offset.is_none() && data.is_none();
    if !fits || needs_data || (offset.is_none() && surface.unpack_buffer.get() != 0) {
        surface.fail(if needed.is_none() {
            glow::INVALID_VALUE
        } else {
            glow::INVALID_OPERATION
        });
        return NOTHING;
    }
    let arrange = |mut data: Vec<u8>| {
        data.truncate(needed.unwrap_or(0));
        arranged(&surface, data, size, format, kind)
    };
    let data = data.map(|data| if data.is_empty() { data } else { arrange(data) });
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
    if let Some(object) = value.as_object() {
        if let Some(thing) = object.downcast_ref::<Thing>() {
            thing.name.set(None);
        }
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
            let mut at = 0;
            $(let $given = $read(given, at, context)?; at += 1;)*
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
                let is = thing.is_some_and(|thing| thing.kind == $kind && thing.name.get().is_some() && Rc::ptr_eq(&thing.owner, &surface));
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

/// A uniform's place, if it's one of this context. Others are skipped.
fn place(surface: &Rc<Surface>, value: &JsValue) -> Option<glow::UniformLocation> {
    let object = value.as_object()?;
    let place = object.downcast_ref::<Place>()?;
    if !Rc::ptr_eq(&place.owner, surface) {
        surface.fail(glow::INVALID_OPERATION);
        return None;
    }
    Some(place.place.clone())
}

macro_rules! uniforms {
    ($($one:literal $set:ident ($($given:ident)*) $read:ident, $many:literal $set_many:ident $read_many:ident $size:literal;)*) => {
        [$(
            ($one, |this, given, context| {
                let mut at = 1;
                $(let $given = $read(given, at, context)?; at += 1;)*
                let _ = at;
                let surface = surface(this)?;
                if let Some(place) = place(&surface, given.get_or_undefined(0)) {
                    // SAFETY: these functions read no memory of the page.
                    unsafe { surface.gl().$set(Some(&place), $($given),*) };
                }
                NOTHING
            }),
            ($many, |this, given, context| {
                let values = $read_many(given.get_or_undefined(1), context)?;
                let surface = surface(this)?;
                let Some(place) = place(&surface, given.get_or_undefined(0)) else {
                    return NOTHING;
                };
                if values.is_empty() || values.len() % $size != 0 {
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
            let turned = given.get_or_undefined(1).to_boolean();
            let surface = surface(this)?;
            let Some(place) = place(&surface, given.get_or_undefined(0)) else {
                return NOTHING;
            };
            if values.is_empty() || values.len() % $size != 0 || (turned && !surface.second) {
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

const PLAIN: [(&str, Work); 49] = plain! {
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
    "renderbufferStorageMultisample" renderbuffer_storage_multisample(a: u, c: i, d: u, e: i, g: i);
    "texStorage2D" tex_storage_2d(a: u, c: i, d: u, e: i, g: i);
    "texStorage3D" tex_storage_3d(a: u, c: i, d: u, e: i, g: i, h: i);
    "copyTexImage2D" copy_tex_image_2d(a: u, c: i, d: u, e: i, g: i, h: i, j: i, k: i);
    "copyTexSubImage2D" copy_tex_sub_image_2d(a: u, c: i, d: i, e: i, g: i, h: i, j: i, k: i);
    "copyTexSubImage3D" copy_tex_sub_image_3d(a: u, c: i, d: i, e: i, g: i, h: i, j: i, k: i, l: i);
    "copyBufferSubData" copy_buffer_sub_data(a: u, c: u, d: i, e: i, g: i);
    "readBufferOf" read_buffer(a: u);
    "beginTransformFeedback" begin_transform_feedback(a: u);
    "endTransformFeedback" end_transform_feedback();
    "pauseTransformFeedback" pause_transform_feedback();
    "resumeTransformFeedback" resume_transform_feedback();
};

const THINGS: [(&str, Work); 24] = things! {
    "createBuffer" create_buffer "deleteBuffer" delete_buffer "isBuffer" BUFFER NativeBuffer;
    "createTexture" create_texture "deleteTexture" delete_texture "isTexture" TEXTURE NativeTexture;
    "createFramebuffer" create_framebuffer "deleteFramebuffer" delete_framebuffer "isFramebuffer" FRAME NativeFramebuffer;
    "createRenderbuffer" create_renderbuffer "deleteRenderbuffer" delete_renderbuffer "isRenderbuffer" RENDER NativeRenderbuffer;
    "createProgram" create_program "deleteProgram" delete_program "isProgram" PROGRAM NativeProgram;
    "createVertexArray" create_vertex_array "deleteVertexArray" delete_vertex_array "isVertexArray" VERTICES NativeVertexArray;
    "createSampler" create_sampler "deleteSampler" delete_sampler "isSampler" SAMPLER NativeSampler;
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

const MATRICES: [(&str, Work); 3] = matrices! {
    "uniformMatrix2fv" uniform_matrix_2_f32_slice 4;
    "uniformMatrix3fv" uniform_matrix_3_f32_slice 9;
    "uniformMatrix4fv" uniform_matrix_4_f32_slice 16;
};

/// Runs `work` with a thing's name, or not at all if the thing isn't one of this
/// context.
fn with_name(
    this: &JsValue,
    value: &JsValue,
    kind: u32,
    work: impl FnOnce(&Surface, Option<NonZeroU32>),
) -> JsResult<JsValue> {
    let surface = surface(this)?;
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
    surface.vertices(|arrays| arrays.sources[index as usize] = source);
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
        with_name(this, given.get_or_undefined(1), BUFFER, |surface, name| {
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
        with_name(
            this,
            given.get_or_undefined(2),
            BUFFER,
            |surface, name| unsafe {
                surface
                    .gl()
                    .bind_buffer_base(target, index, name.map(glow::NativeBuffer));
            },
        )
    }),
    ("bindBufferRange", |this, given, context| {
        let (target, index) = (u(given, 0, context)?, u(given, 1, context)?);
        let (start, size) = (i(given, 3, context)?, i(given, 4, context)?);
        with_name(
            this,
            given.get_or_undefined(2),
            BUFFER,
            |surface, name| unsafe {
                let buffer = name.map(glow::NativeBuffer);
                surface
                    .gl()
                    .bind_buffer_range(target, index, buffer, start, size);
            },
        )
    }),
    ("bindTexture", |this, given, context| {
        let target = u(given, 0, context)?;
        with_name(
            this,
            given.get_or_undefined(1),
            TEXTURE,
            |surface, name| unsafe {
                surface
                    .gl()
                    .bind_texture(target, name.map(glow::NativeTexture));
            },
        )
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
        with_name(
            this,
            given.get_or_undefined(1),
            FRAME,
            |surface, name| unsafe {
                let frame = name
                    .map(glow::NativeFramebuffer)
                    .or(surface.driver.own_picture());
                surface.gl().bind_framebuffer(target, frame);
            },
        )
    }),
    ("bindRenderbuffer", |this, given, context| {
        let target = u(given, 0, context)?;
        with_name(
            this,
            given.get_or_undefined(1),
            RENDER,
            |surface, name| unsafe {
                surface
                    .gl()
                    .bind_renderbuffer(target, name.map(glow::NativeRenderbuffer));
            },
        )
    }),
    ("bindVertexArray", |this, given, _| {
        with_name(
            this,
            given.get_or_undefined(0),
            VERTICES,
            |surface, name| unsafe {
                surface.array_object.set(number(name));
                surface
                    .gl()
                    .bind_vertex_array(name.map(glow::NativeVertexArray));
            },
        )
    }),
    ("renderbufferStorage", |this, given, context| {
        let (target, mut format) = (u(given, 0, context)?, u(given, 1, context)?);
        let (width, height) = (i(given, 2, context)?, i(given, 3, context)?);
        // WebGL 1 doesn't say how big its depth and stencil are.
        if format == glow::DEPTH_STENCIL {
            format = glow::DEPTH24_STENCIL8;
        }
        let surface = surface(this)?;
        // SAFETY: this reads no memory of the page.
        unsafe {
            surface
                .gl()
                .renderbuffer_storage(target, format, width, height)
        };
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
        } else if let Some(data) = bytes(source, context)? {
            unsafe { surface.gl().buffer_data_u8_slice(target, &data, usage) };
        } else {
            surface.fail(glow::INVALID_VALUE);
        }
        NOTHING
    }),
    ("bufferSubData", |this, given, context| {
        let (target, start) = (u(given, 0, context)?, i(given, 1, context)?);
        let data = bytes(given.get_or_undefined(2), context)?;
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
    // sendPacked(target, level, format, x, y, width, height, data, whether it's a part)
    ("sendPacked", |this, given, context| {
        let (target, level, format) = (
            u(given, 0, context)?,
            i(given, 1, context)?,
            u(given, 2, context)?,
        );
        let (x, y) = (i(given, 3, context)?, i(given, 4, context)?);
        let (width, height) = (i(given, 5, context)?, i(given, 6, context)?);
        let data = bytes(given.get_or_undefined(7), context)?.unwrap_or_default();
        let is_part = b(given, 8, context)?;
        let surface = surface(this)?;
        if surface.unpack_buffer.get() != 0 {
            surface.fail(glow::INVALID_OPERATION);
            return NOTHING;
        }
        let gl = surface.gl();
        // SAFETY: the driver is told how much data there is.
        unsafe {
            if is_part {
                let data = glow::CompressedPixelUnpackData::Slice(&data);
                gl.compressed_tex_sub_image_2d(target, level, x, y, width, height, format, data);
            } else {
                let size = data.len() as i32;
                gl.compressed_tex_image_2d(
                    target,
                    level,
                    format as i32,
                    width,
                    height,
                    0,
                    size,
                    &data,
                );
            }
        }
        NOTHING
    }),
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
    // readPixels(x, y, width, height, format, kind) gives the bytes back.
    ("read", |this, given, context| {
        let (x, y) = (i(given, 0, context)?, i(given, 1, context)?);
        let (width, height) = (i(given, 2, context)?, i(given, 3, context)?);
        let (format, kind) = (u(given, 4, context)?, u(given, 5, context)?);
        let room = given.get_or_undefined(6).to_length(context)? as usize;
        let surface = surface(this)?;
        let gl = surface.gl();
        let needed = pixel_size(format, kind)
            .and_then(|pixel| picture_size(gl, true, [width, height, 1], pixel));
        let Some(needed) =
            needed.filter(|needed| *needed <= room && surface.pack_buffer.get() == 0)
        else {
            surface.fail(glow::INVALID_OPERATION);
            return NOTHING;
        };
        let mut data = vec![0; needed];
        // SAFETY: there is room for all that the driver writes.
        unsafe {
            let target = glow::PixelPackData::Slice(Some(&mut data));
            gl.read_pixels(x, y, width, height, format, kind, target);
        }
        buffer(&data, context)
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
                surface.gl().use_program(name.map(glow::NativeProgram));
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
        Ok(JsObject::from_proto_and_data(proto, Place { owner, place }).into())
    }),
    ("activeAttribute", |this, given, context| {
        let index = u(given, 1, context)?;
        let mut found = None;
        with_one(
            this,
            given.get_or_undefined(0),
            PROGRAM,
            |surface, name| unsafe {
                found = surface
                    .gl()
                    .get_active_attribute(glow::NativeProgram(name), index);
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
                found = surface
                    .gl()
                    .get_active_uniform(glow::NativeProgram(name), index);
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
    ("texNumber", |this, given, context| {
        let (target, what) = (u(given, 0, context)?, u(given, 1, context)?);
        Ok(unsafe { surface(this)?.gl().get_tex_parameter_i32(target, what) }.into())
    }),
    // number(what, how many): `webgl.js` knows what comes in which form.
    ("numbers", |this, given, context| {
        let (what, count) = (
            u(given, 0, context)?,
            i(given, 1, context)?.clamp(1, 4) as usize,
        );
        let surface = surface(this)?;
        // Room for the longest answers, whatever the driver thinks of the question.
        let mut values = [0.0; 64];
        unsafe { surface.gl().get_parameter_f32_slice(what, &mut values) };
        let values: Vec<JsValue> = values[..count]
            .iter()
            .map(|value| JsValue::from(f64::from(*value)))
            .collect();
        Ok(JsArray::from_iter(values, context).into())
    }),
    ("words", |this, given, context| {
        let what = u(given, 0, context)?;
        let surface = surface(this)?;
        if !matches!(
            what,
            glow::VENDOR | glow::RENDERER | glow::VERSION | glow::SHADING_LANGUAGE_VERSION
        ) {
            return Ok(JsValue::null());
        }
        Ok(JsString::from(unsafe { surface.gl().get_parameter_string(what) }).into())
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
        surface.showed.set(false);
        changed(this, &surface)?;
        NOTHING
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
    });
    {
        let sheet = canvas
            .downcast_ref::<Canvas>()
            .ok_or_else(|| wrong("This is no canvas"))?;
        let source = Rc::downgrade(&surface);
        sheet.sheet.borrow_mut().feed = Some(Box::new(move || source.upgrade()?.news()));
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
