//! Reads JSON text straight into values.

use crate::{
    Context, JsNativeError, JsObject, JsResult, JsStr, JsString, JsValue,
    builtins::Array,
    property::{PropertyDescriptor, PropertyKey},
};
use boa_string::JsStrVariant;

/// The names of properties come again and again, so the last ones are kept.
const NAMES: usize = 256;
/// Longer names than this are rarely repeated.
const LONGEST_NAME: usize = 64;
/// How much of the text around a mistake its message shows, to either side.
const AROUND: usize = 10;

/// A Latin-1 or UTF-16 code unit.
trait Unit: Copy + Into<u16> {
    fn text(units: &[Self]) -> JsStr<'_>;
}

impl Unit for u8 {
    fn text(units: &[Self]) -> JsStr<'_> {
        JsStr::latin1(units)
    }
}

impl Unit for u16 {
    fn text(units: &[Self]) -> JsStr<'_> {
        JsStr::utf16(units)
    }
}

/// An array or object that isn't complete yet.
enum Open {
    Array(Vec<JsValue>),
    /// With the name of the property whose value comes next.
    Object(JsObject, PropertyKey),
}

/// Where the text isn't JSON.
struct Mistake;

struct Reader<'a, U> {
    text: &'a [U],
    at: usize,
    names: Vec<Option<PropertyKey>>,
    /// Texts with escapes are put together here.
    built: Vec<u16>,
}

/// Does what `JSON.parse` does without a reviver.
pub(super) fn read(text: &JsString, context: &mut Context) -> JsResult<JsValue> {
    match text.as_str().variant() {
        JsStrVariant::Latin1(units) => Reader::new(units).read(context),
        JsStrVariant::Utf16(units) => Reader::new(units).read(context),
    }
}

impl<'a, U: Unit> Reader<'a, U> {
    fn new(text: &'a [U]) -> Self {
        Self {
            text,
            at: 0,
            names: vec![None; NAMES],
            built: Vec::new(),
        }
    }

    fn read(mut self, context: &mut Context) -> JsResult<JsValue> {
        match self.values(context) {
            Ok(value) => Ok(value),
            Err(Mistake) => Err(JsNativeError::syntax().with_message(self.message()).into()),
        }
    }

    /// The same words as in other browsers. Some pages look at them.
    fn message(&self) -> String {
        let show = |from: usize, to: usize| JsString::from(U::text(&self.text[from..to])).to_std_string_escaped();
        let length = self.text.len();
        let Some(&unit) = self.text.get(self.at) else {
            return "Unexpected end of JSON input".to_owned();
        };
        let whole = show(0, length.min(20));
        if length < 20 && (whole == "undefined" || whole == "[object Object]") {
            return format!("\"{whole}\" is not valid JSON");
        }
        let token = String::from_utf16_lossy(&[unit.into()]);
        let (from, to) = if length <= 2 * AROUND {
            (0, length)
        } else {
            let to = (self.at + AROUND).min(length);
            (self.at.saturating_sub(AROUND), to)
        };
        let before = if from > 0 { "..." } else { "" };
        let after = if to < length { "..." } else { "" };
        let part = show(from, to);
        format!("Unexpected token '{token}', {before}\"{part}\"{after} is not valid JSON")
    }

    fn peek(&self) -> Option<u16> {
        self.text.get(self.at).map(|unit| (*unit).into())
    }

    /// The next code unit that isn't white space.
    fn next(&mut self) -> Option<u16> {
        loop {
            let unit = self.peek()?;
            if !matches!(unit, 0x20 | 0x0a | 0x0d | 0x09) {
                return Some(unit);
            }
            self.at += 1;
        }
    }

    fn expect(&mut self, wanted: u8) -> Result<(), Mistake> {
        if self.next() != Some(u16::from(wanted)) {
            return Err(Mistake);
        }
        self.at += 1;
        Ok(())
    }

    fn word(&mut self, word: &str, value: JsValue) -> Result<JsValue, Mistake> {
        for wanted in word.bytes() {
            if self.peek() != Some(u16::from(wanted)) {
                return Err(Mistake);
            }
            self.at += 1;
        }
        Ok(value)
    }

    /// Reads everything. What is open is kept in a list, so that deep nesting can't use up the
    /// stack.
    fn values(&mut self, context: &mut Context) -> Result<JsValue, Mistake> {
        let mut around: Vec<Open> = Vec::new();
        loop {
            let first = self.next().ok_or(Mistake)?;
            let mut value = match u8::try_from(first).map_err(|_| Mistake)? {
                b'"' => self.string()?.into(),
                b'[' => {
                    self.at += 1;
                    if self.next() != Some(u16::from(b']')) {
                        around.push(Open::Array(Vec::new()));
                        continue;
                    }
                    self.at += 1;
                    Array::create_array_from_list([], context).into()
                }
                b'{' => {
                    self.at += 1;
                    let object = JsObject::with_object_proto(context.intrinsics());
                    if self.next() != Some(u16::from(b'}')) {
                        let name = self.name()?;
                        around.push(Open::Object(object, name));
                        continue;
                    }
                    self.at += 1;
                    object.into()
                }
                b't' => self.word("true", true.into())?,
                b'f' => self.word("false", false.into())?,
                b'n' => self.word("null", JsValue::null())?,
                _ => self.number()?,
            };

            // The value may be the last one of what is around it, and that of what is around that.
            loop {
                let Some(open) = around.last_mut() else {
                    return match self.next() {
                        None => Ok(value),
                        Some(_) => Err(Mistake),
                    };
                };
                let end = match open {
                    Open::Array(values) => {
                        values.push(value);
                        b']'
                    }
                    Open::Object(object, name) => {
                        let property = PropertyDescriptor::builder()
                            .value(value)
                            .writable(true)
                            .enumerable(true)
                            .configurable(true)
                            .build();
                        object.borrow_mut().insert(name.clone(), property);
                        b'}'
                    }
                };
                match self.next() {
                    Some(unit) if unit == u16::from(b',') => {
                        self.at += 1;
                        if let Some(Open::Object(_, name)) = around.last_mut() {
                            *name = self.name()?;
                        }
                        break;
                    }
                    Some(unit) if unit == u16::from(end) => self.at += 1,
                    _ => return Err(Mistake),
                }
                value = match around.pop() {
                    Some(Open::Array(values)) => {
                        Array::create_array_from_list(values, context).into()
                    }
                    Some(Open::Object(object, _)) => object.into(),
                    None => return Err(Mistake),
                };
            }
        }
    }

    /// The name of a property, with the colon after it.
    fn name(&mut self) -> Result<PropertyKey, Mistake> {
        if self.next() != Some(u16::from(b'"')) {
            return Err(Mistake);
        }
        let from = self.at + 1;
        let mut hash = 0usize;
        let mut to = from;
        while let Some(unit) = self.text.get(to).map(|unit| (*unit).into()) {
            if unit == u16::from(b'"') || unit == u16::from(b'\\') || to - from > LONGEST_NAME {
                break;
            }
            hash = hash.wrapping_mul(31).wrapping_add(usize::from(unit));
            to += 1;
        }
        let is_plain = self.text.get(to).map(|unit| (*unit).into()) == Some(u16::from(b'"'));
        let place = (hash ^ (hash >> 8)) % NAMES;
        if is_plain
            && let Some(PropertyKey::String(name)) = &self.names[place]
            && name.as_str() == U::text(&self.text[from..to])
        {
            let name = PropertyKey::String(name.clone());
            self.at = to + 1;
            self.expect(b':')?;
            return Ok(name);
        }
        let name = PropertyKey::from(self.string()?);
        self.expect(b':')?;
        if is_plain {
            self.names[place] = Some(name.clone());
        }
        Ok(name)
    }

    fn string(&mut self) -> Result<JsString, Mistake> {
        self.at += 1;
        let from = self.at;
        loop {
            match self.peek().ok_or(Mistake)? {
                0x22 => break,
                0x5c => return self.escaped(from),
                0..0x20 => return Err(Mistake),
                _ => self.at += 1,
            }
        }
        let text = &self.text[from..self.at];
        self.at += 1;
        Ok(JsString::from(U::text(text)))
    }

    /// Reads the rest of a text that began at `from` and has an escape here.
    fn escaped(&mut self, from: usize) -> Result<JsString, Mistake> {
        self.built.clear();
        let begun = &self.text[from..self.at];
        self.built.extend(begun.iter().map(|unit| (*unit).into()));
        loop {
            let unit = self.peek().ok_or(Mistake)?;
            match unit {
                0x22 => break,
                0x5c => {
                    self.at += 1;
                    let escape = self.peek().ok_or(Mistake)?;
                    let unit = match u8::try_from(escape).map_err(|_| Mistake)? {
                        b'"' | b'\\' | b'/' => escape,
                        b'b' => 0x08,
                        b'f' => 0x0c,
                        b'n' => 0x0a,
                        b'r' => 0x0d,
                        b't' => 0x09,
                        b'u' => self.hex()?,
                        _ => return Err(Mistake),
                    };
                    self.built.push(unit);
                }
                0..0x20 => return Err(Mistake),
                _ => self.built.push(unit),
            }
            self.at += 1;
        }
        self.at += 1;
        if self.built.iter().all(|unit| *unit <= 0xff) {
            let text: Vec<u8> = self.built.iter().map(|unit| *unit as u8).collect();
            return Ok(JsString::from(JsStr::latin1(&text)));
        }
        Ok(JsString::from(&self.built[..]))
    }

    /// The four digits after `\u`. Ends at the last one.
    fn hex(&mut self) -> Result<u16, Mistake> {
        let mut unit = 0;
        for _ in 0..4 {
            self.at += 1;
            let digit = self.peek().ok_or(Mistake)?;
            let digit = char::from_u32(digit.into()).and_then(|digit| digit.to_digit(16));
            unit = unit << 4 | digit.ok_or(Mistake)? as u16;
        }
        Ok(unit)
    }

    /// Goes past digits, of which there has to be one.
    fn digits(&mut self) -> Result<(), Mistake> {
        let from = self.at;
        while self.peek().is_some_and(|unit| (0x30..0x3a).contains(&unit)) {
            self.at += 1;
        }
        if self.at == from { Err(Mistake) } else { Ok(()) }
    }

    fn number(&mut self) -> Result<JsValue, Mistake> {
        let from = self.at;
        let is_negative = self.peek() == Some(u16::from(b'-'));
        if is_negative {
            self.at += 1;
        }
        let first = self.at;
        if self.peek() == Some(u16::from(b'0')) {
            self.at += 1;
        } else {
            self.digits()?;
        }
        let mut is_whole = true;
        if self.peek() == Some(u16::from(b'.')) {
            is_whole = false;
            self.at += 1;
            self.digits()?;
        }
        if matches!(self.peek(), Some(0x45 | 0x65)) {
            is_whole = false;
            self.at += 1;
            if matches!(self.peek(), Some(0x2b | 0x2d)) {
                self.at += 1;
            }
            self.digits()?;
        }
        // Up to nine digits fit into an `i32`.
        if is_whole && self.at - first < 10 {
            let digits = self.text[first..self.at].iter();
            let number = digits.fold(0, |number, unit| {
                let unit: u16 = (*unit).into();
                number * 10 + i32::from(unit) - 0x30
            });
            return Ok(match (is_negative, number) {
                (true, 0) => JsValue::from(-0.0),
                (true, number) => JsValue::from(-number),
                (false, number) => JsValue::from(number),
            });
        }
        let text = self.text[from..self.at].iter();
        let text: Vec<u8> = text.map(|unit| (*unit).into() as u8).collect();
        let number: f64 = fast_float2::parse(&text).map_err(|_| Mistake)?;
        Ok(JsValue::from(number))
    }
}
