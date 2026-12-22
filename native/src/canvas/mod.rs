//! Canvases. Scripts call the functions here directly, as methods of their drawing contexts.
//! What is rare, or easier to say in a script, is in `web/canvas.js`.

mod driver;
pub use driver::empty_queue;
pub mod letters;
pub mod pictures;
pub mod sheet;
mod webgl;

use anyrender::{PaintScene, RenderContext, Scene};
use blitz_dom::CopyStyleGetters;
use blitz_dom::node::{ComputedStyles, Widget};
use blitz_vibey_script::{document_of, node_of};
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsFunction};
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::property::{Attribute, PropertyDescriptor};
use boa_engine::value::JsValue;
use boa_engine::{
    Context, JsArgs, JsData, JsError, JsNativeError, JsResult, JsString, NativeFunction, Source,
    js_string,
};
use boa_gc::{Finalize, GcRefCell, Trace};
use kurbo::{Affine, BezPath, Point, Vec2};
use letters::{Font, Line};
use parley::FontContext;
use peniko::{Blob, ImageAlphaType, ImageData, ImageFormat, ImageQuality, ImageSampler};
use pictures::{decode, encode, find, premultiplied};
use sheet::{Gradient, GradientKind, Ink, Picture, Pixels, Sheet, State, Tiles, Trail};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use tiny_skia::{BlendMode, Color, FillRule, LineCap, LineJoin};

/// A drawing context. The element and the window share its pixels.
#[derive(Trace, Finalize, JsData)]
struct Canvas {
    #[unsafe_ignore_trace]
    sheet: Rc<RefCell<Sheet>>,
    #[unsafe_ignore_trace]
    fonts: Arc<Mutex<FontContext>>,
    /// What scripts set as fill and stroke, now and in every saved state.
    given: GcRefCell<Vec<[JsValue; 2]>>,
}

#[derive(Trace, Finalize, JsData)]
struct Shown(#[unsafe_ignore_trace] Rc<Picture>);

#[derive(Trace, Finalize, JsData)]
struct Shades(#[unsafe_ignore_trace] Rc<RefCell<Gradient>>);

#[derive(Trace, Finalize, JsData)]
struct Repeated(#[unsafe_ignore_trace] Rc<Tiles>);

#[derive(Trace, Finalize, JsData)]
struct Way(#[unsafe_ignore_trace] RefCell<Trail>);

pub type Work = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

const NOTHING: JsResult<JsValue> = Ok(JsValue::undefined());

/// Ways of mixing, by the names that scripts use.
const BLENDS: [(&str, BlendMode); 26] = [
    ("source-over", BlendMode::SourceOver),
    ("source-in", BlendMode::SourceIn),
    ("source-out", BlendMode::SourceOut),
    ("source-atop", BlendMode::SourceAtop),
    ("destination-over", BlendMode::DestinationOver),
    ("destination-in", BlendMode::DestinationIn),
    ("destination-out", BlendMode::DestinationOut),
    ("destination-atop", BlendMode::DestinationAtop),
    ("lighter", BlendMode::Plus),
    ("copy", BlendMode::Source),
    ("xor", BlendMode::Xor),
    ("multiply", BlendMode::Multiply),
    ("screen", BlendMode::Screen),
    ("overlay", BlendMode::Overlay),
    ("darken", BlendMode::Darken),
    ("lighten", BlendMode::Lighten),
    ("color-dodge", BlendMode::ColorDodge),
    ("color-burn", BlendMode::ColorBurn),
    ("hard-light", BlendMode::HardLight),
    ("soft-light", BlendMode::SoftLight),
    ("difference", BlendMode::Difference),
    ("exclusion", BlendMode::Exclusion),
    ("hue", BlendMode::Hue),
    ("saturation", BlendMode::Saturation),
    ("color", BlendMode::Color),
    ("luminosity", BlendMode::Luminosity),
];

// --- What scripts hand over ---------------------------------------------------

fn wrong(message: &'static str) -> JsError {
    JsNativeError::typ().with_message(message).into()
}

/// An error with a name, as the rules for canvases want them.
fn exception(name: &str, message: &str, context: &mut Context) -> JsError {
    let kind = context
        .global_object()
        .get(js_string!("DOMException"), context);
    let made = kind.and_then(|kind| {
        let kind = kind
            .as_constructor()
            .ok_or_else(|| wrong("Illegal value"))?;
        let words = [message, name].map(|word| JsString::from(word).into());
        kind.construct(&words, None, context)
    });
    made.map_or_else(|error| error, |made| JsError::from_opaque(made.into()))
}

fn with<R>(this: &JsValue, work: impl FnOnce(&mut Sheet) -> R) -> JsResult<R> {
    let object = this.as_object();
    let canvas = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Canvas>());
    let canvas = canvas.ok_or_else(|| wrong("Illegal invocation"))?;
    Ok(work(&mut canvas.sheet.borrow_mut()))
}

/// Paths belong to a context, or stand on their own.
fn with_trail(this: &JsValue, work: impl FnOnce(&mut Trail, Affine)) -> JsResult<JsValue> {
    let object = this.as_object();
    if let Some(way) = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Way>())
    {
        work(&mut way.0.borrow_mut(), Affine::IDENTITY);
        return NOTHING;
    }
    with(this, |sheet| work(&mut sheet.trail, sheet.state.matrix))?;
    NOTHING
}

/// Numbers from `first` on. Nothing, if one of them is endless: drawing then does nothing.
fn numbers<const N: usize>(
    arguments: &[JsValue],
    first: usize,
    context: &mut Context,
) -> JsResult<Option<[f64; N]>> {
    if arguments.len() < first + N {
        return Err(wrong("Not enough arguments"));
    }
    let mut all = [0.0; N];
    for (number, argument) in all.iter_mut().zip(&arguments[first..]) {
        *number = match argument.as_number() {
            Some(number) => number,
            None => argument.to_number(context)?,
        };
    }
    Ok(all.iter().all(|number| number.is_finite()).then_some(all))
}

fn words(arguments: &[JsValue], at: usize, context: &mut Context) -> JsResult<String> {
    let text = arguments.get_or_undefined(at).to_string(context)?;
    Ok(text.to_std_string_lossy())
}

fn rule_in(arguments: &[JsValue]) -> FillRule {
    let even = |one: &JsValue| one.as_string().is_some_and(|one| one == "evenodd");
    if arguments.iter().any(even) {
        FillRule::EvenOdd
    } else {
        FillRule::Winding
    }
}

/// The path a script named, moved to where the context is. Otherwise the context's own.
fn path_for(sheet: &Sheet, named: Option<&JsValue>) -> BezPath {
    let object = named.and_then(JsValue::as_object);
    let way = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Way>());
    way.map_or_else(
        || sheet.trail.0.clone(),
        |way| sheet.state.matrix * way.0.borrow().0.clone(),
    )
}

/// How many of the arguments name a path.
fn named(arguments: &[JsValue]) -> Option<&JsValue> {
    let first = arguments.first()?;
    let is_way = first.as_object().is_some_and(|object| object.is::<Way>());
    is_way.then_some(first)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_hex_color(bytes: &[u8]) -> Option<Color> {
    match bytes.len() {
        4 => {
            let r = hex_nibble(bytes[1])?;
            let g = hex_nibble(bytes[2])?;
            let b = hex_nibble(bytes[3])?;
            Some(Color::from_rgba8(r * 17, g * 17, b * 17, 255))
        }
        7 => {
            let r = (hex_nibble(bytes[1])? << 4) | hex_nibble(bytes[2])?;
            let g = (hex_nibble(bytes[3])? << 4) | hex_nibble(bytes[4])?;
            let b = (hex_nibble(bytes[5])? << 4) | hex_nibble(bytes[6])?;
            Some(Color::from_rgba8(r, g, b, 255))
        }
        9 => {
            let r = (hex_nibble(bytes[1])? << 4) | hex_nibble(bytes[2])?;
            let g = (hex_nibble(bytes[3])? << 4) | hex_nibble(bytes[4])?;
            let b = (hex_nibble(bytes[5])? << 4) | hex_nibble(bytes[6])?;
            let a = (hex_nibble(bytes[7])? << 4) | hex_nibble(bytes[8])?;
            Some(Color::from_rgba8(r, g, b, a))
        }
        _ => None,
    }
}

fn color_of(text: &str) -> Option<Color> {
    let text = text.trim();
    if text.as_bytes().first() == Some(&b'#')
        && let Some(c) = parse_hex_color(text.as_bytes())
    {
        return Some(c);
    }
    if text.eq_ignore_ascii_case("currentcolor") {
        return Some(Color::BLACK);
    }
    thread_local! {
        static CACHE: RefCell<std::collections::HashMap<String, Option<Color>>> =
            RefCell::new(std::collections::HashMap::new());
    }
    CACHE.with(|cache| {
        if let Some(&hit) = cache.borrow().get(text) {
            return hit;
        }
        let parsed = color::parse_color(text).ok().map(|c| {
            let [red, green, blue, alpha] =
                c.to_alpha_color::<color::Srgb>().to_rgba8().to_u8_array();
            Color::from_rgba8(red, green, blue, alpha)
        });
        let mut map = cache.borrow_mut();
        if map.len() >= 1024 {
            map.clear();
        }
        map.insert(text.to_owned(), parsed);
        parsed
    })
}

/// A color as scripts get it back.
fn written(color: Color) -> String {
    let color = color.to_color_u8();
    let (red, green, blue) = (color.red(), color.green(), color.blue());
    if color.alpha() == 255 {
        return format!("#{red:02x}{green:02x}{blue:02x}");
    }
    let alpha = f64::from(color.alpha()) / 255.0;
    let short = (alpha * 100.0).round() / 100.0;
    let exact = (short * 255.0).round() == f64::from(color.alpha());
    let alpha = if exact {
        short
    } else {
        (alpha * 1000.0).round() / 1000.0
    };
    format!("rgba({red}, {green}, {blue}, {alpha})")
}

/// Pixels to draw, from a picture or another canvas, and whether the page may read them.
fn source(value: &JsValue) -> JsResult<Option<(Arc<Pixels>, bool)>> {
    let object = value
        .as_object()
        .ok_or_else(|| wrong("This can't be drawn"))?;
    if let Some(shown) = object.downcast_ref::<Shown>() {
        return Ok(Some((Arc::clone(&shown.0.pixels), shown.0.clean)));
    }
    with(value, |sheet| {
        let clean = sheet.clean;
        sheet.shown().map(|pixels| (Arc::clone(pixels), clean))
    })
}

/// A picture that came from `shown`.
pub fn picture_in(value: &JsValue) -> Option<Rc<Picture>> {
    let object = value.as_object()?;
    let shown = object.downcast_ref::<Shown>()?;
    Some(Rc::clone(&shown.0))
}

fn list(numbers: impl IntoIterator<Item = f64>, context: &mut Context) -> JsValue {
    JsArray::from_iter(numbers.into_iter().map(JsValue::from), context).into()
}

fn buffer(bytes: &[u8], context: &mut Context) -> JsResult<JsValue> {
    let block = boa_engine::builtins::array_buffer::AlignedVec::from_slice(64, bytes);
    Ok(JsArrayBuffer::from_byte_block(block, context)?.into())
}

fn bytes_in(value: &JsValue) -> JsResult<JsArrayBuffer> {
    JsArrayBuffer::from_object(value.as_object().ok_or_else(|| wrong("No bytes"))?)
}

// --- Methods of contexts and paths --------------------------------------------

const PATHS: [(&str, usize, Work); 9] = [
    ("closePath", 0, |this, _, _| {
        with_trail(this, |trail, _| trail.close())
    }),
    ("moveTo", 2, |this, arguments, context| {
        let Some([x, y]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        with_trail(this, |trail, matrix| trail.go(matrix * Point::new(x, y)))
    }),
    ("lineTo", 2, |this, arguments, context| {
        let Some([x, y]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        with_trail(this, |trail, matrix| trail.line(matrix * Point::new(x, y)))
    }),
    ("quadraticCurveTo", 4, |this, arguments, context| {
        let Some([a, b, x, y]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        with_trail(this, |trail, matrix| {
            trail.bend(matrix * Point::new(a, b), matrix * Point::new(x, y))
        })
    }),
    ("bezierCurveTo", 6, |this, arguments, context| {
        let Some([a, b, c, d, x, y]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        with_trail(this, |trail, matrix| {
            let [by, and, to] = [(a, b), (c, d), (x, y)].map(|point| matrix * Point::from(point));
            trail.curve(by, and, to);
        })
    }),
    ("arcTo", 5, |this, arguments, context| {
        let Some([a, b, x, y, radius]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        if radius < 0.0 {
            return Err(exception(
                "IndexSizeError",
                "The radius is negative",
                context,
            ));
        }
        with_trail(this, |trail, matrix| {
            trail.round(matrix, Point::new(a, b), Point::new(x, y), radius)
        })
    }),
    ("rect", 4, |this, arguments, context| {
        let Some(rect) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        with_trail(this, |trail, matrix| trail.rect(matrix, rect))
    }),
    ("arc", 5, |this, arguments, context| {
        let Some([x, y, radius, from, to]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        let back = arguments.get_or_undefined(5).to_boolean();
        bow(
            this,
            Point::new(x, y),
            Vec2::new(radius, radius),
            0.0,
            [from, to],
            back,
            context,
        )
    }),
    ("ellipse", 7, |this, arguments, context| {
        let Some([x, y, across, down, turned, from, to]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        let back = arguments.get_or_undefined(7).to_boolean();
        bow(
            this,
            Point::new(x, y),
            Vec2::new(across, down),
            turned,
            [from, to],
            back,
            context,
        )
    }),
];

fn bow(
    this: &JsValue,
    center: Point,
    radii: Vec2,
    turned: f64,
    angles: [f64; 2],
    back: bool,
    context: &mut Context,
) -> JsResult<JsValue> {
    if radii.x < 0.0 || radii.y < 0.0 {
        return Err(exception(
            "IndexSizeError",
            "The radius is negative",
            context,
        ));
    }
    with_trail(this, |trail, matrix| {
        trail.bow(matrix, center, radii, turned, angles, back)
    })
}

/// Sets a number of a context, if it makes sense.
fn set(
    this: &JsValue,
    arguments: &[JsValue],
    context: &mut Context,
    change: fn(&mut State, f64),
) -> JsResult<JsValue> {
    if let Some([number]) = numbers(arguments, 0, context)? {
        with(this, |sheet| change(&mut sheet.state, number))?;
    }
    NOTHING
}

/// Moves what follows.
fn turn(this: &JsValue, by: Affine) -> JsResult<JsValue> {
    with(this, |sheet| sheet.state.matrix *= by)?;
    NOTHING
}

const METHODS: [(&str, usize, Work); 27] = [
    ("save", 0, |this, _, _| {
        with(this, Sheet::save)?;
        let object = this.as_object();
        if let Some(canvas) = object
            .as_ref()
            .and_then(|object| object.downcast_ref::<Canvas>())
        {
            let mut given = canvas.given.borrow_mut();
            let now = given.last().cloned().unwrap_or_default();
            given.push(now);
        }
        NOTHING
    }),
    ("restore", 0, |this, _, _| {
        let object = this.as_object();
        if with(this, Sheet::restore)?
            && let Some(canvas) = object
                .as_ref()
                .and_then(|object| object.downcast_ref::<Canvas>())
        {
            canvas.given.borrow_mut().pop();
        }
        NOTHING
    }),
    ("beginPath", 0, |this, _, _| {
        with(this, |sheet| sheet.trail.0.truncate(0))?;
        NOTHING
    }),
    ("fillRect", 4, |this, arguments, context| {
        let Some(rect) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        with(this, |sheet| sheet.fill_rect(rect))?;
        NOTHING
    }),
    ("clearRect", 4, |this, arguments, context| {
        let Some(rect) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        with(this, |sheet| sheet.clear(rect))?;
        NOTHING
    }),
    ("strokeRect", 4, |this, arguments, context| {
        let Some(rect) = numbers::<4>(arguments, 0, context)? else {
            return NOTHING;
        };
        with(this, |sheet| sheet.stroke_rect(rect))?;
        NOTHING
    }),
    ("fill", 0, |this, arguments, _| {
        with(this, |sheet| {
            let rule = rule_in(arguments);
            match named(arguments) {
                Some(way) => {
                    let path = path_for(sheet, Some(way));
                    sheet.fill(&path, rule);
                }
                None => sheet.fill_current(rule),
            }
        })?;
        NOTHING
    }),
    ("stroke", 0, |this, arguments, _| {
        with(this, |sheet| match named(arguments) {
            Some(way) => {
                let path = path_for(sheet, Some(way));
                sheet.stroke(&path);
            }
            None => sheet.stroke_current(),
        })?;
        NOTHING
    }),
    ("clip", 0, |this, arguments, _| {
        with(this, |sheet| {
            let path = path_for(sheet, named(arguments));
            sheet.clip(&path, rule_in(arguments));
        })?;
        NOTHING
    }),
    ("isPointInPath", 2, |this, arguments, context| {
        let way = named(arguments);
        let Some([x, y]) = numbers(arguments, way.iter().count(), context)? else {
            return Ok(false.into());
        };
        with(this, |sheet| {
            let path = path_for(sheet, way);
            sheet
                .is_inside(&path, rule_in(arguments), Point::new(x, y))
                .into()
        })
    }),
    ("isPointInStroke", 2, |this, arguments, context| {
        let way = named(arguments);
        let Some([x, y]) = numbers(arguments, way.iter().count(), context)? else {
            return Ok(false.into());
        };
        with(this, |sheet| {
            let path = path_for(sheet, way);
            sheet.is_on_line(&path, Point::new(x, y)).into()
        })
    }),
    ("scale", 2, |this, arguments, context| {
        let Some([x, y]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        turn(this, Affine::scale_non_uniform(x, y))
    }),
    ("rotate", 1, |this, arguments, context| {
        let Some([angle]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        turn(this, Affine::rotate(angle))
    }),
    ("translate", 2, |this, arguments, context| {
        let Some([x, y]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        turn(this, Affine::translate((x, y)))
    }),
    ("transform", 6, |this, arguments, context| {
        let Some(matrix) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        turn(this, Affine::new(matrix))
    }),
    ("setTransform", 0, |this, arguments, context| {
        let matrix = if arguments.len() >= 6 {
            numbers(arguments, 0, context)?
        } else {
            match arguments.first().and_then(JsValue::as_object) {
                Some(matrix) => {
                    let mut all = Affine::IDENTITY.as_coeffs();
                    for (number, name) in all.iter_mut().zip(["a", "b", "c", "d", "e", "f"]) {
                        let value = matrix.get(JsString::from(name), context)?;
                        if !value.is_undefined() {
                            *number = value.to_number(context)?;
                        }
                    }
                    all.iter().all(|number| number.is_finite()).then_some(all)
                }
                None if arguments.is_empty() => Some(Affine::IDENTITY.as_coeffs()),
                None => return Err(wrong("Not a matrix")),
            }
        };
        if let Some(matrix) = matrix {
            with(this, |sheet| sheet.state.matrix = Affine::new(matrix))?;
        }
        NOTHING
    }),
    ("resetTransform", 0, |this, _, _| {
        with(this, |sheet| sheet.state.matrix = Affine::IDENTITY)?;
        NOTHING
    }),
    ("fillText", 3, |this, arguments, context| {
        write(this, arguments, context, false)
    }),
    ("strokeText", 3, |this, arguments, context| {
        write(this, arguments, context, true)
    }),
    ("setLineDash", 1, |this, arguments, context| {
        let lengths = arguments.get_or_undefined(0);
        let lengths = lengths.as_object().ok_or_else(|| wrong("Not a list"))?;
        let count = lengths
            .get(js_string!("length"), context)?
            .to_length(context)?;
        let mut dash = Vec::new();
        for at in 0..count.min(10_000) {
            dash.push(lengths.get(at, context)?.to_number(context)?);
        }
        if dash
            .iter()
            .all(|length| length.is_finite() && *length >= 0.0)
        {
            if dash.len() % 2 == 1 {
                dash.extend_from_within(..);
            }
            with(this, |sheet| sheet.state.dash = dash.into())?;
        }
        NOTHING
    }),
    ("getLineDash", 0, |this, _, context| {
        let dash = with(this, |sheet| Rc::clone(&sheet.state.dash))?;
        Ok(list(dash.iter().copied(), context))
    }),
    ("createLinearGradient", 4, |this, arguments, context| {
        with(this, |_| ())?;
        let Some([a, b, c, d]) = numbers(arguments, 0, context)? else {
            return Err(wrong("Not a number"));
        };
        shades(
            GradientKind::Line(Point::new(a, b), Point::new(c, d)),
            context,
        )
    }),
    ("createRadialGradient", 6, |this, arguments, context| {
        with(this, |_| ())?;
        let Some([a, b, small, c, d, large]) = numbers(arguments, 0, context)? else {
            return Err(wrong("Not a number"));
        };
        if small < 0.0 || large < 0.0 {
            return Err(exception(
                "IndexSizeError",
                "The radius is negative",
                context,
            ));
        }
        shades(
            GradientKind::Circles(Point::new(a, b), small, Point::new(c, d), large),
            context,
        )
    }),
    ("createConicGradient", 3, |this, arguments, context| {
        with(this, |_| ())?;
        let Some([angle, x, y]) = numbers(arguments, 0, context)? else {
            return Err(wrong("Not a number"));
        };
        shades(GradientKind::Cone(Point::new(x, y), angle), context)
    }),
    ("isContextLost", 0, |_, _, _| Ok(false.into())),
    ("reset", 0, |this, _, _| {
        restart(this, None)?;
        NOTHING
    }),
    // Nothing on a canvas can have the focus, so there's nothing to draw around it.
    ("drawFocusIfNeeded", 1, |_, _, _| NOTHING),
];

/// Empties a canvas, with another size or the same.
fn restart(this: &JsValue, size: Option<(u32, u32)>) -> JsResult<()> {
    with(this, |sheet| {
        let (width, height) = size.unwrap_or((sheet.width, sheet.height));
        sheet.reset(width, height);
    })?;
    let object = this.as_object();
    if let Some(canvas) = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Canvas>())
    {
        *canvas.given.borrow_mut() = vec![<[JsValue; 2]>::default()];
    }
    Ok(())
}

/// Properties of contexts, with how to read and set them.
const PROPERTIES: [(&str, Work, Work); 17] = [
    (
        "fillStyle",
        |this, _, _| ink(this, 0),
        |this, arguments, _| set_ink(this, arguments, 0),
    ),
    (
        "strokeStyle",
        |this, _, _| ink(this, 1),
        |this, arguments, _| set_ink(this, arguments, 1),
    ),
    (
        "globalAlpha",
        |this, _, _| {
            with(this, |sheet| {
                (f64::from(sheet.state.alpha * 1e6).round() / 1e6).into()
            })
        },
        |this, arguments, context| {
            set(this, arguments, context, |state, alpha| {
                if (0.0..=1.0).contains(&alpha) {
                    state.alpha = alpha as f32;
                }
            })
        },
    ),
    (
        "globalCompositeOperation",
        |this, _, _| {
            let blend = with(this, |sheet| sheet.state.blend)?;
            let name = BLENDS.iter().find(|(_, other)| *other == blend);
            Ok(js_string!(name.map_or("source-over", |(name, _)| name)).into())
        },
        |this, arguments, context| {
            let name = words(arguments, 0, context)?;
            if let Some((_, blend)) = BLENDS.iter().find(|(other, _)| *other == name) {
                with(this, |sheet| sheet.state.blend = *blend)?;
            }
            NOTHING
        },
    ),
    (
        "lineWidth",
        |this, _, _| with(this, |sheet| sheet.state.width.into()),
        |this, arguments, context| {
            set(this, arguments, context, |state, width| {
                if width > 0.0 {
                    state.width = width;
                }
            })
        },
    ),
    (
        "miterLimit",
        |this, _, _| with(this, |sheet| sheet.state.miter.into()),
        |this, arguments, context| {
            set(this, arguments, context, |state, miter| {
                if miter > 0.0 {
                    state.miter = miter;
                }
            })
        },
    ),
    (
        "lineDashOffset",
        |this, _, _| with(this, |sheet| sheet.state.dash_offset.into()),
        |this, arguments, context| {
            set(this, arguments, context, |state, offset| {
                state.dash_offset = offset
            })
        },
    ),
    (
        "lineCap",
        |this, _, _| {
            let cap = with(this, |sheet| sheet.state.cap)?;
            Ok(js_string!(match cap {
                LineCap::Butt => "butt",
                LineCap::Round => "round",
                LineCap::Square => "square",
            })
            .into())
        },
        |this, arguments, context| {
            let cap = match words(arguments, 0, context)?.as_str() {
                "butt" => LineCap::Butt,
                "round" => LineCap::Round,
                "square" => LineCap::Square,
                _ => return NOTHING,
            };
            with(this, |sheet| sheet.state.cap = cap)?;
            NOTHING
        },
    ),
    (
        "lineJoin",
        |this, _, _| {
            let join = with(this, |sheet| sheet.state.join)?;
            Ok(js_string!(match join {
                LineJoin::Round => "round",
                LineJoin::Bevel => "bevel",
                _ => "miter",
            })
            .into())
        },
        |this, arguments, context| {
            let join = match words(arguments, 0, context)?.as_str() {
                "miter" => LineJoin::Miter,
                "round" => LineJoin::Round,
                "bevel" => LineJoin::Bevel,
                _ => return NOTHING,
            };
            with(this, |sheet| sheet.state.join = join)?;
            NOTHING
        },
    ),
    (
        "shadowBlur",
        |this, _, _| with(this, |sheet| sheet.state.shadow.blur.into()),
        |this, arguments, context| {
            set(this, arguments, context, |state, blur| {
                if blur >= 0.0 {
                    state.shadow.blur = blur;
                }
            })
        },
    ),
    (
        "shadowOffsetX",
        |this, _, _| with(this, |sheet| sheet.state.shadow.by.x.into()),
        |this, arguments, context| {
            set(this, arguments, context, |state, by| state.shadow.by.x = by)
        },
    ),
    (
        "shadowOffsetY",
        |this, _, _| with(this, |sheet| sheet.state.shadow.by.y.into()),
        |this, arguments, context| {
            set(this, arguments, context, |state, by| state.shadow.by.y = by)
        },
    ),
    (
        "shadowColor",
        |this, _, _| {
            with(this, |sheet| {
                JsString::from(written(sheet.state.shadow.color)).into()
            })
        },
        |this, arguments, context| {
            if let Some(color) = color_of(&words(arguments, 0, context)?) {
                with(this, |sheet| sheet.state.shadow.color = color)?;
            }
            NOTHING
        },
    ),
    (
        "imageSmoothingEnabled",
        |this, _, _| with(this, |sheet| sheet.state.smooth.into()),
        |this, arguments, _| {
            let smooth = arguments.get_or_undefined(0).to_boolean();
            with(this, |sheet| sheet.state.smooth = smooth)?;
            NOTHING
        },
    ),
    (
        "imageSmoothingQuality",
        |this, _, _| with(this, |sheet| js_string!(sheet.state.quality).into()),
        |this, arguments, context| {
            choose(
                this,
                arguments,
                context,
                &["low", "medium", "high"],
                |state, quality| state.quality = quality,
            )
        },
    ),
    (
        "textAlign",
        |this, _, _| with(this, |sheet| js_string!(sheet.state.align).into()),
        |this, arguments, context| {
            let all = &["start", "end", "left", "right", "center"];
            choose(this, arguments, context, all, |state, align| {
                state.align = align
            })
        },
    ),
    (
        "textBaseline",
        |this, _, _| with(this, |sheet| js_string!(sheet.state.baseline).into()),
        |this, arguments, context| {
            let all = &[
                "alphabetic",
                "top",
                "hanging",
                "middle",
                "ideographic",
                "bottom",
            ];
            choose(this, arguments, context, all, |state, baseline| {
                state.baseline = baseline
            })
        },
    ),
];

/// Sets one of a few words. Others are ignored.
fn choose(
    this: &JsValue,
    arguments: &[JsValue],
    context: &mut Context,
    all: &[&'static str],
    change: fn(&mut State, &'static str),
) -> JsResult<JsValue> {
    let word = words(arguments, 0, context)?;
    if let Some(word) = all.iter().find(|other| **other == word) {
        with(this, |sheet| change(&mut sheet.state, word))?;
    }
    NOTHING
}

fn ink(this: &JsValue, which: usize) -> JsResult<JsValue> {
    let color = with(this, |sheet| {
        let ink = if which == 0 {
            &sheet.state.fill
        } else {
            &sheet.state.stroke
        };
        match ink {
            Ink::Color(color) => Some(*color),
            _ => None,
        }
    })?;
    if let Some(color) = color {
        return Ok(JsString::from(written(color)).into());
    }
    let object = this.as_object();
    let canvas = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Canvas>());
    let given = canvas.and_then(|canvas| Some(canvas.given.borrow().last()?[which].clone()));
    Ok(given.unwrap_or_default())
}

fn set_ink(this: &JsValue, arguments: &[JsValue], which: usize) -> JsResult<JsValue> {
    let value = arguments.get_or_undefined(0);
    let object = this.as_object();
    let canvas = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Canvas>());
    let canvas = canvas.ok_or_else(|| wrong("Illegal invocation"))?;
    let mut given = canvas.given.borrow_mut();
    let Some(now) = given.last_mut() else {
        return NOTHING;
    };
    // Games set the same color over and over.
    if now[which].strict_equals(value) && !value.is_undefined() {
        return NOTHING;
    }
    let ink = if let Some(text) = value.as_string() {
        let fast = text.as_str().as_latin1().and_then(|bytes| {
            (bytes.first() == Some(&b'#'))
                .then(|| parse_hex_color(bytes))
                .flatten()
        });
        fast.or_else(|| color_of(&text.to_std_string_lossy()))
            .map(Ink::Color)
    } else {
        value.as_object().and_then(|object| {
            let shades = object.downcast_ref::<Shades>();
            let shades = shades.map(|shades| Ink::Gradient(Rc::clone(&shades.0)));
            shades.or_else(|| Some(Ink::Tiles(Rc::clone(&object.downcast_ref::<Repeated>()?.0))))
        })
    };
    let Some(ink) = ink else {
        return NOTHING;
    };
    now[which] = value.clone();
    let mut sheet = canvas.sheet.borrow_mut();
    if which == 0 {
        sheet.state.fill = ink;
    } else {
        sheet.state.stroke = ink;
    }
    NOTHING
}

/// The prototypes of what contexts make, where `create…` finds them.
#[derive(Trace, Finalize, JsData)]
struct Kinds {
    context: JsObject,
    path: JsObject,
    gradient: JsObject,
    pattern: JsObject,
}

fn kind(context: &Context, pick: fn(&Kinds) -> &JsObject) -> Option<JsObject> {
    context.get_data::<Kinds>().map(|kinds| pick(kinds).clone())
}

fn shades(kind_of: GradientKind, context: &mut Context) -> JsResult<JsValue> {
    let gradient = Shades(Rc::new(RefCell::new(Gradient::new(kind_of))));
    let proto = kind(context, |kinds| &kinds.gradient);
    Ok(JsObject::from_proto_and_data(proto, gradient).into())
}

// --- Text ---------------------------------------------------------------------

/// A line of text in the context's font, and how far its start is from where it's drawn.
fn measured(this: &JsValue, text: &str) -> JsResult<(Rc<Line>, Vec2)> {
    let object = this.as_object();
    let canvas = object
        .as_ref()
        .and_then(|object| object.downcast_ref::<Canvas>());
    let canvas = canvas.ok_or_else(|| wrong("Illegal invocation"))?;
    let sheet = canvas.sheet.borrow();
    let state = &sheet.state;
    let text = text.replace(['\t', '\n', '\r', '\u{b}', '\u{c}'], " ");
    let mut fonts = canvas.fonts.lock().expect("no panics while held");
    let line = letters::line(&mut fonts, &state.font, &text);
    let backwards = state.direction == "rtl";
    let across = match state.align {
        "center" => -line.width / 2.0,
        "right" => -line.width,
        "end" if !backwards => -line.width,
        "start" if backwards => -line.width,
        _ => 0.0,
    };
    let down = match state.baseline {
        "top" => line.above,
        "hanging" => line.ascent * 0.8,
        "middle" => (line.above - line.below) / 2.0,
        "ideographic" | "bottom" => -line.below,
        _ => 0.0,
    };
    Ok((line, Vec2::new(across, down)))
}

fn write(
    this: &JsValue,
    arguments: &[JsValue],
    context: &mut Context,
    outline: bool,
) -> JsResult<JsValue> {
    let text = words(arguments, 0, context)?;
    let Some([x, y]) = numbers(arguments, 1, context)? else {
        return NOTHING;
    };
    let most = match arguments.get(3) {
        Some(most) if !most.is_undefined() => most.to_number(context)?,
        _ => f64::INFINITY,
    };
    if most.is_nan() || most <= 0.0 {
        return NOTHING;
    }
    let (line, by) = measured(this, &text)?;
    let squeeze = if line.width > most {
        most / line.width
    } else {
        1.0
    };
    let place =
        Affine::translate((x, y)) * Affine::scale_non_uniform(squeeze, 1.0) * Affine::translate(by);
    with(this, |sheet| {
        if outline {
            sheet.stroke(&(sheet.state.matrix * place * line.shape.clone()));
        } else {
            sheet.fill_line(&line, place);
        }
    })?;
    NOTHING
}

// --- For `web/canvas.js` ------------------------------------------------------

const TOOLS: [(&str, Work); 19] = [
    // webgl(): the functions for WebGL, and in `script` what `web/webgl.js` makes of
    // them. Most pages never need it, so it isn't there from the start.
    ("webgl", |_, _, context| {
        let calls = JsObject::with_null_proto();
        for (name, work) in webgl::all().chain([("make", webgl::make as Work)]) {
            let work = function(name, 0, work, context);
            calls.set(JsString::from(name), work, true, context)?;
        }
        let script = context.eval(Source::from_bytes(include_str!("../web/webgl.js")))?;
        calls.set(js_string!("script"), script, true, context)?;
        Ok(calls.into())
    }),
    // make(width, height, opaque, element): a context, shown in the element if there is one.
    ("make", |_, arguments, context| {
        let Some([width, height]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        let opaque = arguments.get_or_undefined(2).to_boolean();
        let document = document_of(context).ok_or_else(|| wrong("No document"))?;
        let mut document = document.borrow_mut();
        let sheet = Rc::new(RefCell::new(Sheet::new(
            width as u32,
            height as u32,
            opaque,
        )));
        if let Some(node) = node_of(arguments.get_or_undefined(3)) {
            sheet.borrow_mut().shell = Some(Arc::clone(&document.shell_provider));
            let widget = Show {
                sheet: Rc::clone(&sheet),
                last: None,
            };
            document.set_custom_widget(node, Box::new(widget));
        }
        let canvas = Canvas {
            sheet,
            fonts: document.font_context(),
            given: GcRefCell::new(vec![<[JsValue; 2]>::default()]),
        };
        let proto = kind(context, |kinds| &kinds.context);
        Ok(JsObject::from_proto_and_data(proto, canvas).into())
    }),
    ("resize", |_, arguments, context| {
        let Some([width, height]) = numbers(arguments, 1, context)? else {
            return NOTHING;
        };
        restart(
            arguments.get_or_undefined(0),
            Some((width as u32, height as u32)),
        )?;
        NOTHING
    }),
    // font(context), or font(context, name, families, size, style, weight, width)
    ("font", |_, arguments, context| {
        let this = arguments.get_or_undefined(0);
        if arguments.len() < 7 {
            return with(this, |sheet| {
                JsString::from(sheet.state.font.name.as_str()).into()
            });
        }
        let [name, families, style] = [
            words(arguments, 1, context)?,
            words(arguments, 2, context)?,
            words(arguments, 4, context)?,
        ];
        let Some([size]) = numbers(arguments, 3, context)? else {
            return NOTHING;
        };
        let Some([weight, width]) = numbers(arguments, 5, context)? else {
            return NOTHING;
        };
        with(this, |sheet| {
            let old = &sheet.state.font;
            sheet.state.font = Rc::new(Font {
                name,
                families,
                size: size as f32,
                style,
                weight: weight as f32,
                width: width as f32,
                letter_spacing: old.letter_spacing,
                word_spacing: old.word_spacing,
            });
        })?;
        NOTHING
    }),
    ("spacing", |_, arguments, context| {
        let Some([letters, between]) = numbers(arguments, 1, context)? else {
            return NOTHING;
        };
        with(arguments.get_or_undefined(0), |sheet| {
            let mut font = (*sheet.state.font).clone();
            font.letter_spacing = letters as f32;
            font.word_spacing = between as f32;
            sheet.state.font = Rc::new(font);
        })?;
        NOTHING
    }),
    ("direction", |_, arguments, context| {
        let this = arguments.get_or_undefined(0);
        if arguments.len() < 2 {
            return with(this, |sheet| js_string!(sheet.state.direction).into());
        }
        let all = &["ltr", "rtl", "inherit"];
        choose(this, &arguments[1..], context, all, |state, direction| {
            state.direction = direction
        })
    }),
    ("matrix", |_, arguments, context| {
        let matrix = with(arguments.get_or_undefined(0), |sheet| sheet.state.matrix)?;
        Ok(list(matrix.as_coeffs(), context))
    }),
    // The twelve numbers of a TextMetrics, in the order it has them.
    ("measure", |_, arguments, context| {
        let text = words(arguments, 1, context)?;
        let (line, by) = measured(arguments.get_or_undefined(0), &text)?;
        let ink = line.ink + by;
        let all = [
            line.width,
            -ink.x0,
            ink.x1,
            line.ascent - by.y,
            line.descent + by.y,
            -ink.y0,
            ink.y1,
            line.above - by.y,
            line.below + by.y,
            line.ascent * 0.8 - by.y,
            0.0 - by.y,
            -line.descent - by.y,
        ];
        Ok(list(all, context))
    }),
    // stamp(context, source, the part, the place)
    ("stamp", |_, arguments, context| {
        let Some([a, b, c, d, e, f, g, h]) = numbers(arguments, 2, context)? else {
            return NOTHING;
        };
        let Some((pixels, clean)) = source(arguments.get_or_undefined(1))? else {
            return NOTHING;
        };
        with(arguments.get_or_undefined(0), |sheet| {
            sheet.clean &= clean;
            sheet.stamp(&pixels, [a, b, c, d], [e, f, g, h]);
        })?;
        NOTHING
    }),
    ("pattern", |_, arguments, context| {
        let Some((pixels, clean)) = source(arguments.get_or_undefined(0))? else {
            return NOTHING;
        };
        let tiles = Tiles {
            pixels,
            clean,
            across: arguments.get_or_undefined(1).to_boolean(),
            down: arguments.get_or_undefined(2).to_boolean(),
            matrix: Affine::IDENTITY.into(),
        };
        let proto = kind(context, |kinds| &kinds.pattern);
        Ok(JsObject::from_proto_and_data(proto, Repeated(Rc::new(tiles))).into())
    }),
    // path(nothing, text or another path)
    ("path", |_, arguments, context| {
        let from = arguments.get_or_undefined(0);
        let object = from.as_object();
        let mut trail = Trail::default();
        if let Some(way) = object
            .as_ref()
            .and_then(|object| object.downcast_ref::<Way>())
        {
            trail = way.0.borrow().clone();
        } else if !from.is_undefined() {
            // What comes before a mistake still counts.
            let text = words(arguments, 0, context)?;
            trail.0 = BezPath::from_svg(&text).unwrap_or_default();
        }
        let proto = kind(context, |kinds| &kinds.path);
        Ok(JsObject::from_proto_and_data(proto, Way(RefCell::new(trail))).into())
    }),
    ("addPath", |_, arguments, context| {
        let Some(matrix) = numbers(arguments, 2, context)? else {
            return NOTHING;
        };
        let other = arguments.get_or_undefined(1).as_object();
        let other = other
            .as_ref()
            .and_then(|object| object.downcast_ref::<Way>());
        let other = other.map(|way| way.0.borrow().0.clone());
        let other = Affine::new(matrix) * other.ok_or_else(|| wrong("Not a path"))?;
        with_trail(arguments.get_or_undefined(0), |trail, _| {
            trail.0.extend(other)
        })
    }),
    // read(context, x, y, width, height): bytes, or null if the page may not see them.
    ("read", |_, arguments, context| {
        let Some([x, y, width, height]) = numbers(arguments, 1, context)? else {
            return NOTHING;
        };
        let data = with(arguments.get_or_undefined(0), |sheet| {
            sheet
                .clean
                .then(|| sheet.read(x as i64, y as i64, width as u32, height as u32))
        })?;
        data.map_or(Ok(JsValue::null()), |data| buffer(&data, context))
    }),
    // write(context, bytes, where they start, width, height, x, y, left, top, right, bottom)
    ("write", |_, arguments, context| {
        let Some([start, width, height, x, y, left, top, right, bottom]) =
            numbers(arguments, 2, context)?
        else {
            return NOTHING;
        };
        let bytes = bytes_in(arguments.get_or_undefined(1))?;
        let data = bytes.data().ok_or_else(|| wrong("The bytes are gone"))?;
        let start = start as usize;
        let end = start + width as usize * height as usize * 4;
        let data = data
            .get(start..end)
            .ok_or_else(|| wrong("Not enough bytes"))?;
        let part = [left, top, right, bottom].map(|side| side as i64);
        with(arguments.get_or_undefined(0), |sheet| {
            sheet.write(data, width as u32, [x as i64, y as i64], part)
        })?;
        NOTHING
    }),
    // encode(source, kind, quality): the kind and the file, or null if the page may not see it.
    ("encode", |_, arguments, context| {
        let Some((pixels, clean)) = source(arguments.get_or_undefined(0))? else {
            return NOTHING;
        };
        if !clean {
            return Ok(JsValue::null());
        }
        let quality = arguments.get_or_undefined(2).as_number().unwrap_or(-1.0);
        let Some((name, file)) = encode(&pixels.0, &words(arguments, 1, context)?, quality) else {
            return NOTHING;
        };
        let all = [JsString::from(name).into(), buffer(&file, context)?];
        Ok(JsArray::from_iter(all, context).into())
    }),
    // picture(album, element, address, asks)
    ("picture", |_, arguments, context| {
        let Some([album]) = numbers(arguments, 0, context)? else {
            return NOTHING;
        };
        let node = node_of(arguments.get_or_undefined(1));
        let address = words(arguments, 2, context)?;
        let asks = arguments.get_or_undefined(3).to_boolean();
        let document = document_of(context).ok_or_else(|| wrong("No document"))?;
        let found = find(album as u64, &address, asks, &document.borrow(), node);
        Ok(shown(found.map(Rc::new)))
    }),
    ("decode", |_, arguments, _| {
        let bytes = bytes_in(arguments.get_or_undefined(0))?;
        let data = bytes.data().ok_or_else(|| wrong("The bytes are gone"))?;
        Ok(shown(
            decode(&data).map(|pixels| Picture::new(pixels, true)),
        ))
    }),
    // copy(source, x, y, width, height, new width, new height, smooth, upside down): a picture.
    ("copy", |_, arguments, context| {
        let Some([x, y, width, height, across, down]) = numbers(arguments, 1, context)? else {
            return NOTHING;
        };
        let Some((pixels, clean)) = source(arguments.get_or_undefined(0))? else {
            return NOTHING;
        };
        let mut sheet = Sheet::new(across as u32, down as u32, false);
        sheet.state.smooth = arguments.get_or_undefined(7).to_boolean();
        if arguments.get_or_undefined(8).to_boolean() {
            sheet.state.matrix = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, down]);
        }
        sheet.stamp(&pixels, [x, y, width, height], [0.0, 0.0, across, down]);
        let pixels = sheet.shown().map(Arc::clone);
        Ok(shown(
            pixels.map(|pixels| Rc::new(Picture { pixels, clean })),
        ))
    }),
    // raw(bytes, where they start, width, height): a picture.
    ("raw", |_, arguments, context| {
        let Some([start, width, height]) = numbers(arguments, 1, context)? else {
            return NOTHING;
        };
        let bytes = bytes_in(arguments.get_or_undefined(0))?;
        let data = bytes.data().ok_or_else(|| wrong("The bytes are gone"))?;
        let start = start as usize;
        let data = data.get(start..start + width as usize * height as usize * 4);
        let data = data.ok_or_else(|| wrong("Not enough bytes"))?;
        let pixels = premultiplied(data, width as u32, height as u32);
        Ok(shown(pixels.map(|pixels| Picture::new(pixels, true))))
    }),
];

/// A picture for scripts.
pub fn shown(picture: Option<Rc<Picture>>) -> JsValue {
    picture.map_or_else(JsValue::null, |picture| {
        JsObject::from_proto_and_data(None, Shown(picture)).into()
    })
}

pub fn function(name: &str, length: usize, work: Work, context: &Context) -> JsFunction {
    FunctionObjectBuilder::new(context.realm(), NativeFunction::plain(work))
        .name(JsString::from(name))
        .length(length)
        .build()
}

const CANVAS_SCRIPT: &str = concat!(
    "(function(tools, add, extend, later, worker, document, album, fpBlock, fpSeed, toBytes, toLetters, contents, sizeOf, elementProto, getFrameOf) { \"use strict\";\n",
    include_str!("../web/canvas.js"),
    "\n})",
);

/// Adds a lazy loader for `web/canvas.js` and its 2D/WebGL backing functions.
/// Pages and workers that never touch canvas skip ~145 native functions, 4 prototypes, and 29 KB of JS.
pub fn add_to(tools: &JsObject, context: &mut Context) -> JsResult<()> {
    let loader = function(
        "canvas",
        0,
        |_, _, context| {
            let draw = build_canvas_tools(context)?;
            let bundle = JsObject::with_null_proto();
            bundle.set(js_string!("draw"), draw, true, context)?;
            let script = context.eval(Source::from_bytes(CANVAS_SCRIPT))?;
            bundle.set(js_string!("script"), script, true, context)?;
            Ok(bundle.into())
        },
        context,
    );
    tools.set(js_string!("canvas"), loader, true, context)?;
    Ok(())
}

fn build_canvas_tools(context: &mut Context) -> JsResult<JsValue> {
    let canvas = JsObject::with_null_proto();
    for (name, work) in TOOLS {
        canvas.set(
            JsString::from(name),
            function(name, 0, work, context),
            true,
            context,
        )?;
    }
    canvas.set(
        js_string!("size"),
        function(
            "size",
            0,
            |_, arguments, context| {
                let source = source(arguments.get_or_undefined(0))?;
                let size = source.map(|(pixels, _)| [pixels.0.width(), pixels.0.height()]);
                Ok(list(size.unwrap_or_default().map(f64::from), context))
            },
            context,
        ),
        true,
        context,
    )?;
    let [drawing, path, gradient, pattern] =
        std::array::from_fn(|_| JsObject::with_object_proto(context.intrinsics()));
    let shared = Attribute::WRITABLE | Attribute::CONFIGURABLE | Attribute::ENUMERABLE;
    let mut add = |to: &JsObject, name: &str, length: usize, work: Work| {
        let value = function(name, length, work, context);
        let property = PropertyDescriptor::builder()
            .value(value)
            .writable(shared.writable())
            .enumerable(shared.enumerable())
            .configurable(shared.configurable());
        to.define_property_or_throw(JsString::from(name), property, context)
    };
    for (name, length, work) in METHODS {
        add(&drawing, name, length, work)?;
    }
    for (name, length, work) in PATHS {
        add(&drawing, name, length, work)?;
        add(&path, name, length, work)?;
    }
    add(&gradient, "addColorStop", 2, |this, arguments, context| {
        let offset = arguments.get_or_undefined(0).to_number(context)?;
        let color = words(arguments, 1, context)?;
        let object = this.as_object();
        let shades = object
            .as_ref()
            .and_then(|object| object.downcast_ref::<Shades>());
        let shades = shades.ok_or_else(|| wrong("Illegal invocation"))?;
        if !offset.is_finite() {
            return Err(wrong("The offset isn't a number"));
        }
        if !(0.0..=1.0).contains(&offset) {
            return Err(exception(
                "IndexSizeError",
                "The offset isn't between 0 and 1",
                context,
            ));
        }
        let Some(color) = color_of(&color) else {
            return Err(exception("SyntaxError", "That isn't a color", context));
        };
        shades.0.borrow_mut().stop(offset as f32, color);
        NOTHING
    })?;
    add(&pattern, "setTransform", 0, |this, arguments, context| {
        let mut all = Affine::IDENTITY.as_coeffs();
        if let Some(matrix) = arguments.get_or_undefined(0).as_object() {
            for (number, name) in all.iter_mut().zip(["a", "b", "c", "d", "e", "f"]) {
                let value = matrix.get(JsString::from(name), context)?;
                if !value.is_undefined() {
                    *number = value.to_number(context)?;
                }
            }
        }
        let object = this.as_object();
        let tiles = object
            .as_ref()
            .and_then(|object| object.downcast_ref::<Repeated>());
        let tiles = tiles.ok_or_else(|| wrong("Illegal invocation"))?;
        if all.iter().all(|number| number.is_finite()) {
            tiles.0.matrix.set(Affine::new(all));
        }
        NOTHING
    })?;
    for (name, get, set) in PROPERTIES {
        let property = PropertyDescriptor::builder()
            .get(function(&format!("get {name}"), 0, get, context))
            .set(function(&format!("set {name}"), 1, set, context))
            .enumerable(true)
            .configurable(true);
        drawing.define_property_or_throw(JsString::from(name), property, context)?;
    }
    for (name, proto) in [
        ("drawing", &drawing),
        ("way", &path),
        ("gradient", &gradient),
        ("tiles", &pattern),
    ] {
        canvas.set(JsString::from(name), proto.clone(), true, context)?;
    }
    context.insert_data(Kinds {
        context: drawing,
        path,
        gradient,
        pattern,
    });
    Ok(canvas.into())
}

// --- Showing it ---------------------------------------------------------------

/// Shows a canvas on the page.
struct Show {
    sheet: Rc<RefCell<Sheet>>,
    /// What the window has now.
    last: Option<ImageData>,
}

impl Widget for Show {
    /// A click on it is like a click on any other element.
    fn keeps_events(&self) -> bool {
        false
    }

    fn paint(
        &mut self,
        _: &mut dyn RenderContext,
        styles: &ComputedStyles,
        width: u32,
        height: u32,
        _: f64,
    ) -> Scene {
        let mut scene = Scene::new();
        let mut sheet = self.sheet.borrow_mut();
        if std::mem::take(&mut sheet.fresh) || self.last.is_none() {
            self.last = sheet.for_window().map(|pixels| ImageData {
                data: Blob::new(Arc::clone(pixels) as _),
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::AlphaPremultiplied,
                width: pixels.0.width(),
                height: pixels.0.height(),
            });
        }
        let Some(image) = &self.last else {
            return scene;
        };
        let across = f64::from(width) / f64::from(image.width);
        let down = f64::from(height) / f64::from(image.height);
        let rough =
            styles.clone_image_rendering() != style::computed_values::image_rendering::T::Auto;
        let exact = across == 1.0 && down == 1.0;
        let quality = if rough || exact {
            ImageQuality::Low
        } else {
            ImageQuality::Medium
        };
        let image = peniko::ImageBrush {
            image: image.clone(),
            sampler: ImageSampler::new().with_quality(quality),
        };
        scene.draw_image(image.as_ref(), Affine::scale_non_uniform(across, down));
        scene
    }
}

/// Pixels of a new picture that isn't there yet.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_come_back_as_css_writes_them() {
        let same = |text: &str| color_of(text).map(written);
        assert_eq!(same("Red").as_deref(), Some("#ff0000"));
        assert_eq!(same(" #1234 ").as_deref(), Some("rgba(17, 34, 51, 0.267)"));
        assert_eq!(
            same("rgba(1, 2, 3, 0.5)").as_deref(),
            Some("rgba(1, 2, 3, 0.5)")
        );
        assert_eq!(same("hsl(120 100% 50%)").as_deref(), Some("#00ff00"));
        assert_eq!(same("nonsense"), None);
    }

    #[test]
    fn empty_pictures_are_no_problem() {
        assert!(premultiplied(&[], 0, 0).is_none());
    }
}
