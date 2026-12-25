//! Shortcuts for plain arrays: ones with only elements and a `length`, all stored in a row.
//!
//! Nothing a script can observe happens while their elements are read or written, so the steps of
//! the specification can be done at once. Every function here says when it doesn't apply.

use crate::{
    Context, JsObject, JsResult, JsString, JsValue,
    object::JsPrototype,
    vm::jit::{FieldOrder, NumericOrder},
};
use crate::property::PropertyKey;
use crate::{js_string, value::JsVariant};
use std::{cmp::Ordering, mem::MaybeUninit};

/// Whether nothing in the prototype chain can have elements or react to setting one.
fn nothing_inherited(mut prototype: JsPrototype) -> bool {
    while let Some(object) = prototype {
        if !object.is_array() && !object.is_ordinary() {
            return false;
        }
        let object = object.borrow();
        if !object.properties().has_no_elements() {
            return false;
        }
        prototype = object.prototype();
    }
    true
}

/// Whether the array has just a writable `length`, and can get more elements.
fn is_plain(array: &JsObject, context: &Context) -> bool {
    if !array.is_array() {
        return false;
    }
    let shape = context.intrinsics().templates().array().shape();
    let array = array.borrow();
    array.extensible && array.shape().to_addr_usize() == shape.to_addr_usize()
}

/// Adds the values to the end, and returns the new length.
pub(crate) fn push(array: &JsObject, values: &[JsValue], context: &Context) -> Option<u32> {
    if !is_plain(array, context) || !nothing_inherited(array.prototype()) {
        return None;
    }
    let mut array = array.borrow_mut();
    let properties = array.properties_mut();
    let len = properties.dense_len()?;
    if properties.storage[0].as_i32() != Some(i32::try_from(len).ok()?)
        || len + values.len() >= i32::MAX as usize
    {
        return None;
    }
    for value in values {
        properties.push_dense(value);
    }
    let len = (len + values.len()) as u32;
    properties.storage[0] = JsValue::new(len);
    Some(len)
}

/// All elements, when the array has no holes.
pub(super) fn elements(array: &JsObject, len: u64) -> Option<Vec<JsValue>> {
    if !array.is_array() {
        return None;
    }
    let array = array.borrow();
    let elements = array.properties().dense_elements()?;
    (elements.len() as u64 == len).then_some(elements)
}

/// Replaces all elements, when the array still has as many as there are new ones.
pub(super) fn replace(array: &JsObject, elements: Vec<JsValue>) -> Result<(), Vec<JsValue>> {
    if !array.is_array() {
        return Err(elements);
    }
    let mut array = array.borrow_mut();
    let properties = array.properties_mut();
    if properties.dense_len() != Some(elements.len()) {
        return Err(elements);
    }
    properties.set_dense_elements(&elements);
    Ok(())
}

/// Sorts an array of numbers by size. Returns whether it has nothing else.
pub(super) fn sort_numbers(array: &JsObject, len: u64, order: NumericOrder) -> bool {
    array.is_array()
        && array
            .borrow_mut()
            .properties_mut()
            .sort_dense_numbers(len, order == NumericOrder::Descending)
}

/// Sorts without changing the order of equal items.
///
/// Scripts may compare in ways that aren't an order at all, which the standard library's sort
/// answers with a panic. This one always ends with some arrangement of the same items.
pub(super) fn sort<T>(
    items: &mut Vec<T>,
    mut compare: impl FnMut(&T, &T) -> JsResult<Ordering>,
) -> JsResult<()> {
    /// Groups of this size are sorted by insertion.
    const GROUP: usize = 6;

    let len = items.len();
    // SAFETY: These are copies of the items, only read through references until all comparisons
    // are done. The items themselves stay where they are until they're replaced by the copies,
    // each of which is there exactly once. So nothing is dropped twice, even if `compare` panics.
    unsafe {
        let copy = |items: &[T]| {
            let mut copy = Vec::<MaybeUninit<T>>::with_capacity(len);
            copy.as_mut_ptr()
                .copy_from_nonoverlapping(items.as_ptr().cast(), len);
            copy.set_len(len);
            copy
        };
        let mut from = copy(items);
        let mut to = copy(items);

        for group in from.chunks_mut(GROUP) {
            let size = group.len();
            let group = group.as_mut_ptr().cast::<T>();
            for i in 1..size {
                let item = group.add(i).cast::<MaybeUninit<T>>().read();
                let mut j = i;
                while j > 0 && compare(item.assume_init_ref(), &*group.add(j - 1))?.is_lt() {
                    group.add(j - 1).copy_to_nonoverlapping(group.add(j), 1);
                    j -= 1;
                }
                group.add(j).cast::<MaybeUninit<T>>().write(item);
            }
        }

        let mut size = GROUP;
        while size < len {
            for start in (0..len).step_by(size * 2) {
                let middle = (start + size).min(len);
                let end = (middle + size).min(len);
                let source = from.as_ptr().cast::<T>();
                let mut out = to.as_mut_ptr().cast::<T>().add(start);
                let (mut left, left_end) = (source.add(start), source.add(middle));
                let (mut right, right_end) = (left_end, source.add(end));
                if middle == end || !compare(&*right, &*left_end.sub(1))?.is_lt() {
                    out.copy_from_nonoverlapping(left, end - start);
                    continue;
                }
                while left < left_end && right < right_end {
                    let smaller = compare(&*right, &*left)?.is_lt();
                    let next = if smaller { right } else { left };
                    out.copy_from_nonoverlapping(next, 1);
                    out = out.add(1);
                    right = right.add(usize::from(smaller));
                    left = left.add(usize::from(!smaller));
                }
                let rest = left_end.offset_from_unsigned(left);
                out.copy_from_nonoverlapping(left, rest);
                out.add(rest)
                    .copy_from_nonoverlapping(right, right_end.offset_from_unsigned(right));
            }
            std::mem::swap(&mut from, &mut to);
            size *= 2;
        }
        items
            .as_mut_ptr()
            .copy_from_nonoverlapping(from.as_ptr().cast(), len);
    }
    Ok(())
}

/// The text that the default sort compares an element by, if making it runs no script.
/// The outer option is empty when it might run script; the inner one is empty when the element
/// is undefined.
fn default_key(value: &JsValue) -> Option<Option<JsString>> {
    Some(match value.variant() {
        // Undefined values go to the end, whatever they would say as text.
        JsVariant::Undefined => None,
        JsVariant::Null => Some(js_string!("null")),
        JsVariant::Boolean(true) => Some(js_string!("true")),
        JsVariant::Boolean(false) => Some(js_string!("false")),
        JsVariant::Integer32(integer) => Some(JsString::from(integer)),
        JsVariant::Float64(rational) => Some(JsString::from(rational)),
        JsVariant::String(string) => Some(string),
        // Objects can have their own toString or valueOf, and symbols can't become text.
        JsVariant::Object(_) | JsVariant::Symbol(_) | JsVariant::BigInt(_) => return None,
    })
}

fn by_key(a: &Option<JsString>, b: &Option<JsString>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => a.cmp(b),
    }
}

/// Sorts a plain array the default way, by the text of its elements, making that text once for
/// each element. Returns whether it did.
pub(super) fn sort_default(array: &JsObject, len: u64, context: &Context) -> bool {
    if !is_plain(array, context) || !nothing_inherited(array.prototype()) {
        return false;
    }
    let mut borrowed = array.borrow_mut();
    let properties = borrowed.properties_mut();
    if properties.dense_len().map(|len| len as u64) != Some(len) {
        return false;
    }
    let Some(elements) = properties.dense_elements() else {
        return false;
    };
    let mut keyed = Vec::with_capacity(elements.len());
    for (index, element) in elements.iter().enumerate() {
        let Some(key) = default_key(element) else {
            return false;
        };
        keyed.push((key, index as u32));
    }
    // Stable, as the sort of the specification is.
    keyed.sort_by(|a, b| by_key(&a.0, &b.0));
    if keyed
        .iter()
        .enumerate()
        .all(|(to, (_, from))| to == *from as usize)
    {
        return true;
    }
    let sorted: Vec<JsValue> = keyed
        .iter()
        .map(|(_, from)| elements[*from as usize].clone())
        .collect();
    properties.set_dense_elements(&sorted);
    true
}

/// The number a property holds on an object, read as a script would read it without running any
/// script. The outer option is empty when reading it could run script or give something that
/// isn't a number. The inner one is empty when the property is missing and reads as undefined.
fn field_number(value: &JsValue, name: &PropertyKey) -> Option<Option<f64>> {
    let object = value.as_object()?;
    if !object.is_ordinary() {
        return None;
    }
    let found = {
        let object = object.borrow();
        match object.shape().lookup(name) {
            Some(slot) => {
                if slot.attributes.is_accessor_descriptor() || slot.attributes.bits() & 0b0010_0000 != 0 {
                    return None;
                }
                Some(object.properties().storage.get(slot.index as usize)?.clone())
            }
            None => None,
        }
    };
    let found = match found {
        Some(found) => found,
        None => {
            // Not its own: it must not be anywhere above either, so it reads as undefined.
            let mut prototype = object.prototype();
            while let Some(parent) = prototype {
                if !parent.is_ordinary() {
                    return None;
                }
                let parent = parent.borrow();
                if parent.shape().lookup(name).is_some() {
                    return None;
                }
                if let PropertyKey::Index(index) = name
                    && parent.properties().get_dense_property(index.get()).is_some()
                {
                    return None;
                }
                prototype = parent.prototype();
            }
            return Some(None);
        }
    };
    match found.variant() {
        JsVariant::Integer32(integer) => Some(Some(f64::from(integer))),
        JsVariant::Float64(rational) => Some(Some(rational)),
        // Anything else is turned into a number, which can run script.
        _ => None,
    }
}

/// Sorts a plain array of objects by one numeric property of each, reading that property once
/// for each object. Returns whether it did.
pub(super) fn sort_by_field(array: &JsObject, len: u64, order: &FieldOrder) -> bool {
    if !array.is_array() {
        return false;
    }
    if !array.borrow().extensible {
        return false;
    }
    if !nothing_inherited(array.prototype()) {
        return false;
    }
    let name = PropertyKey::from(order.name.clone());
    let mut borrowed = array.borrow_mut();
    let properties = borrowed.properties_mut();
    if properties.dense_len().map(|len| len as u64) != Some(len) {
        return false;
    }
    let Some(elements) = properties.dense_elements() else {
        return false;
    };
    let mut keyed = Vec::with_capacity(elements.len());
    for (index, element) in elements.iter().enumerate() {
        // A missing property or a NaN makes differences that aren't an order, so leave those.
        let Some(Some(key)) = field_number(element, &name) else {
            return false;
        };
        if key.is_nan() {
            return false;
        }
        keyed.push((key, index as u32));
    }
    keyed.sort_by(|a, b| {
        let ordering = a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal);
        if order.descending {
            ordering.reverse()
        } else {
            ordering
        }
    });
    if keyed
        .iter()
        .enumerate()
        .all(|(to, (_, from))| to == *from as usize)
    {
        return true;
    }
    let sorted: Vec<JsValue> = keyed
        .iter()
        .map(|(_, from)| elements[*from as usize].clone())
        .collect();
    properties.set_dense_elements(&sorted);
    true
}
