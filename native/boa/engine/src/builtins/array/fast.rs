//! Shortcuts for plain arrays: ones with only elements and a `length`, all stored in a row.
//!
//! Nothing a script can observe happens while their elements are read or written, so the steps of
//! the specification can be done at once. Every function here says when it doesn't apply.

use crate::{
    Context, JsObject, JsResult, JsValue,
    object::JsPrototype,
    vm::jit::NumericOrder,
};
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
