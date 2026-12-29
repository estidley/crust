//! Writes values as JSON text.

use crate::{
    Context, JsExpect, JsNativeError, JsObject, JsResult, JsStr, JsString, JsValue, js_string,
    object::shape::{Shape, slot::SlotAttributes},
    property::{PropertyKey, PropertyNameKind},
};
use boa_string::JsStrVariant;
use rustc_hash::FxHashSet;

use super::RawJson;

/// Text that grows. One byte per letter is enough until the first letter outside Latin-1.
enum Text {
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

impl Text {
    fn len(&self) -> usize {
        match self {
            Self::Latin1(text) => text.len(),
            Self::Utf16(text) => text.len(),
        }
    }

    fn cut(&mut self, length: usize) {
        match self {
            Self::Latin1(text) => text.truncate(length),
            Self::Utf16(text) => text.truncate(length),
        }
    }

    fn push(&mut self, letter: u8) {
        match self {
            Self::Latin1(text) => text.push(letter),
            Self::Utf16(text) => text.push(letter.into()),
        }
    }

    fn latin1(&mut self, more: &[u8]) {
        match self {
            Self::Latin1(text) => text.extend_from_slice(more),
            Self::Utf16(text) => text.extend(more.iter().map(|letter| u16::from(*letter))),
        }
    }

    fn utf16(&mut self) -> &mut Vec<u16> {
        if let Self::Latin1(text) = self {
            *self = Self::Utf16(text.iter().map(|letter| u16::from(*letter)).collect());
        }
        match self {
            Self::Utf16(text) => text,
            Self::Latin1(_) => unreachable!("it was changed above"),
        }
    }

    fn string(&mut self, more: &JsString) {
        match more.as_str().variant() {
            JsStrVariant::Latin1(more) => self.latin1(more),
            JsStrVariant::Utf16(more) => self.utf16().extend_from_slice(more),
        }
    }

    /// `25.5.2.2 QuoteJSONString ( value )`
    fn quoted(&mut self, value: &JsString) {
        self.push(b'"');
        match value.as_str().variant() {
            JsStrVariant::Latin1(value) => {
                let mut rest = value;
                while let Some(at) = rest.iter().position(|unit| escape((*unit).into())) {
                    self.latin1(&rest[..at]);
                    self.escaped(rest[at].into());
                    rest = &rest[at + 1..];
                }
                self.latin1(rest);
            }
            JsStrVariant::Utf16(value) => {
                let mut from = 0;
                let mut at = 0;
                while let Some(&unit) = value.get(at) {
                    let is_pair = matches!(unit, 0xd800..0xdc00)
                        && matches!(value.get(at + 1), Some(0xdc00..0xe000));
                    if is_pair {
                        at += 2;
                        continue;
                    }
                    if escape(unit) || matches!(unit, 0xd800..0xe000) {
                        self.utf16().extend_from_slice(&value[from..at]);
                        self.escaped(unit);
                        from = at + 1;
                    }
                    at += 1;
                }
                self.utf16().extend_from_slice(&value[from..]);
            }
        }
        self.push(b'"');
    }

    fn escaped(&mut self, unit: u16) {
        let short = match unit {
            0x08 => b'b',
            0x09 => b't',
            0x0a => b'n',
            0x0c => b'f',
            0x0d => b'r',
            0x22 => b'"',
            0x5c => b'\\',
            _ => return self.latin1(format!("\\u{unit:04x}").as_bytes()),
        };
        self.latin1(&[b'\\', short]);
    }

    /// Write a primitive after any toJSON and replacer calls.
    fn primitive(&mut self, value: &JsValue) -> bool {
        if let Some(text) = value.as_string() {
            self.quoted(&text);
        } else if value.is_null() {
            self.latin1(b"null");
        } else if let Some(boolean) = value.as_boolean() {
            self.latin1(if boolean { b"true" } else { b"false" });
        } else if let Some(number) = value.as_number() {
            if number.is_finite() {
                self.latin1(ryu_js::Buffer::new().format_finite(number).as_bytes());
            } else {
                self.latin1(b"null");
            }
        } else {
            return false;
        }
        true
    }

    fn finish(self) -> JsString {
        match self {
            Self::Latin1(text) => JsString::from(JsStr::latin1(&text)),
            Self::Utf16(text) => JsString::from(&text[..]),
        }
    }
}

const fn escape(unit: u16) -> bool {
    unit < 0x20 || unit == 0x22 || unit == 0x5c
}

/// Keep the shared shape alive while its slot indices are cached.
struct Record {
    shape: Shape,
    fields: Vec<(JsString, usize)>,
}

impl Record {
    fn new(shape: &Shape) -> Option<Self> {
        let mut fields = Vec::new();
        for key in shape.keys() {
            let PropertyKey::String(name) = &key else {
                continue;
            };
            let slot = shape.lookup(&key)?;
            if slot.attributes.contains(SlotAttributes::ENUMERABLE) {
                if slot.attributes.is_accessor_descriptor() {
                    return None;
                }
                fields.push((name.clone(), slot.index as usize));
            }
        }
        Some(Self {
            shape: shape.clone(),
            fields,
        })
    }
}

pub(super) struct Writer {
    record: Option<Record>,
    pub(super) replacer: Option<JsObject>,
    /// The only properties to write, if the page named some.
    pub(super) names: Option<Vec<JsString>>,
    /// What each level is indented by.
    pub(super) gap: JsString,
    text: Text,
    /// The objects around the current value.
    around: FxHashSet<JsObject>,
}

impl Writer {
    pub(super) fn new(
        replacer: Option<JsObject>,
        names: Option<Vec<JsString>>,
        gap: JsString,
    ) -> Self {
        Self {
            record: None,
            replacer,
            names,
            gap,
            text: Text::Latin1(Vec::new()),
            around: FxHashSet::default(),
        }
    }

    /// The text for `value`, or `undefined` if there is none, as for functions.
    pub(super) fn write(mut self, value: JsValue, context: &mut Context) -> JsResult<JsValue> {
        // Only a replacer can see the object around the outermost value.
        let holder = if self.replacer.is_some() {
            let holder = JsObject::with_object_proto(context.intrinsics());
            holder
                .create_data_property_or_throw(js_string!(), value.clone(), context)
                .js_expect("CreateDataPropertyOrThrow should never fail here")?;
            Some(holder)
        } else {
            None
        };
        let key = PropertyKey::from(js_string!());
        if self.property(&key, value, holder.as_ref(), context)? {
            return Ok(self.text.finish().into());
        }
        Ok(JsValue::undefined())
    }

    /// `25.5.2.1 SerializeJSONProperty ( state, key, holder )`, with the value already read. Says
    /// whether there was something to write.
    fn property(
        &mut self,
        key: &PropertyKey,
        mut value: JsValue,
        holder: Option<&JsObject>,
        context: &mut Context,
    ) -> JsResult<bool> {
        if value.is_object() || value.is_bigint() {
            let to_json = value.get_v(js_string!("toJSON"), context)?;
            if let Some(to_json) = to_json.as_callable() {
                value = to_json.call(&value, &[key.clone().into()], context)?;
            }
        }
        if let (Some(replacer), Some(holder)) = (&self.replacer, holder) {
            let holder = holder.clone().into();
            value = replacer.call(&holder, &[key.clone().into(), value], context)?;
        }
        if let Some(object) = value.as_object() {
            if object.is::<f64>() {
                value = value.to_number(context)?.into();
            } else if object.is::<JsString>() {
                value = value.to_string(context)?.into();
            } else if let Some(boolean) = object.downcast_ref::<bool>().map(|boolean| *boolean) {
                value = boolean.into();
            } else if object.is::<crate::JsBigInt>() {
                return Err(big());
            } else if object.is::<RawJson>() {
                let raw = object.get(js_string!("rawJSON"), context)?;
                let raw = raw.as_string();
                if let Some(raw) = &raw {
                    self.text.string(raw);
                }
                return Ok(raw.is_some());
            }
        }

        if let Some(object) = value.as_object() {
            if object.is_callable() {
                return Ok(false);
            }
            if !self.around.insert(object.clone()) {
                return Err(JsNativeError::typ()
                    .with_message("Converting circular structure to JSON")
                    .into());
            }
            if object.is_array_abstract()? {
                self.array(&object, context)?;
            } else {
                self.object(&object, context)?;
            }
            self.around.remove(&object);
            return Ok(true);
        }
        if value.is_bigint() {
            return Err(big());
        }
        Ok(self.text.primitive(&value))
    }

    /// After toJSON, a flat ordinary object can be written without any more
    /// calls into JS. Check every field before writing or invoking a getter.
    fn record(&mut self, object: &JsObject) -> bool {
        if self.replacer.is_some()
            || self.names.is_some()
            || !self.gap.is_empty()
            || !object.is_ordinary()
        {
            return false;
        }
        let data = object.borrow();
        let props = data.properties();
        let shape = data.shape();
        // Indexed properties are independent of the shape, even on a cache hit.
        if !shape.is_shared() || props.index_property_keys().next().is_some() {
            return false;
        }
        if self
            .record
            .as_ref()
            .is_none_or(|r| r.shape.to_addr_usize() != shape.to_addr_usize())
        {
            self.record = Record::new(shape);
        }
        let Some(record) = &self.record else {
            return false;
        };
        for &(_, index) in &record.fields {
            let value = &props.storage[index];
            if value.is_object() || value.is_bigint() {
                return false;
            }
        }
        self.text.push(b'{');
        let mut first = true;
        for (name, index) in &record.fields {
            let value = &props.storage[*index];
            if value.is_undefined() || value.is_symbol() {
                continue;
            }
            if !first {
                self.text.push(b',');
            }
            first = false;
            self.text.quoted(name);
            self.text.push(b':');
            self.text.primitive(value);
        }
        self.text.push(b'}');
        true
    }

    /// A new line for what is inside `levels` objects.
    fn line(&mut self, levels: usize) {
        if !self.gap.is_empty() {
            self.text.push(b'\n');
            for _ in 0..levels {
                self.text.string(&self.gap);
            }
        }
    }

    /// `25.5.2.4 SerializeJSONObject ( state, value )`
    fn object(&mut self, object: &JsObject, context: &mut Context) -> JsResult<()> {
        let level = self.around.len();
        if self.record(object) {
            return Ok(());
        }
        let names = if let Some(names) = &self.names {
            names.clone()
        } else {
            let names = object.enumerable_own_property_names(PropertyNameKind::Key, context)?;
            let names = names.iter().map(|name| name.to_string(context));
            names.collect::<JsResult<Vec<_>>>()?
        };
        self.text.push(b'{');
        let mut is_empty = true;
        for name in names {
            let before = self.text.len();
            if !is_empty {
                self.text.push(b',');
            }
            self.line(level);
            self.text.quoted(&name);
            self.text.push(b':');
            if !self.gap.is_empty() {
                self.text.push(b' ');
            }
            let key = PropertyKey::from(name);
            let value = object.get(key.clone(), context)?;
            if self.property(&key, value, Some(object), context)? {
                is_empty = false;
            } else {
                self.text.cut(before);
            }
        }
        if !is_empty {
            self.line(level - 1);
        }
        self.text.push(b'}');
        Ok(())
    }

    /// `25.5.2.5 SerializeJSONArray ( state, value )`
    fn array(&mut self, array: &JsObject, context: &mut Context) -> JsResult<()> {
        let level = self.around.len();
        let length = array.length_of_array_like(context)?;
        self.text.push(b'[');
        for index in 0..length {
            if index > 0 {
                self.text.push(b',');
            }
            self.line(level);
            let key = PropertyKey::from(index);
            let value = array.get(key.clone(), context)?;
            if !self.property(&key, value, Some(array), context)? {
                self.text.latin1(b"null");
            }
        }
        if length > 0 {
            self.line(level - 1);
        }
        self.text.push(b']');
        Ok(())
    }
}

fn big() -> crate::JsError {
    JsNativeError::typ()
        .with_message("Do not know how to serialize a BigInt")
        .into()
}
