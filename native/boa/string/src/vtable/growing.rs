//! A buffer that strings built by repeated appending share.
//!
//! `s += part` would copy all of `s` every time if every string owned exactly its own characters.
//! Instead, a long result is a slice of a buffer with room to spare. Appending to the slice that
//! ends where the buffer's characters end writes the new part behind it, which no other slice can
//! see, and makes a longer slice.

use super::JsStringVTable;
use crate::iter::CodePointsIter;
use crate::{JsStr, JsStrVariant, JsString, JsStringKind, alloc_overflow};
use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::cell::Cell;
use std::process::abort;
use std::ptr::NonNull;

/// Results shorter than this are copied, which is faster than a slice with its own buffer.
const SHORTEST: usize = 128;

/// The shared buffer. Only slices refer to it, so it never appears as a string itself.
#[repr(C)]
pub(crate) struct GrowingString {
    /// Embedded `VTable` - must be the first field for vtable dispatch.
    vtable: JsStringVTable,
    refcount: Cell<usize>,
    /// How many characters are written.
    used: Cell<usize>,
    /// How many characters fit.
    capacity: usize,
    latin1: bool,
}

impl GrowingString {
    fn layout(capacity: usize, latin1: bool) -> Option<Layout> {
        let size = capacity.checked_mul(if latin1 { 1 } else { 2 })?;
        let (layout, offset) = Layout::new::<Self>()
            .extend(Layout::from_size_align(size, 2).ok()?)
            .ok()?;
        debug_assert_eq!(offset, size_of::<Self>());
        Some(layout.pad_to_align())
    }

    fn allocate(capacity: usize, latin1: bool) -> JsString {
        let Some(layout) = Self::layout(capacity, latin1) else {
            alloc_overflow()
        };
        // SAFETY: The layout has the size of the header at least, so it isn't zero-sized.
        let Some(buffer) = NonNull::new(unsafe { alloc(layout) }.cast::<Self>()) else {
            handle_alloc_error(layout)
        };
        // SAFETY: Just allocated with the layout of the header and the characters.
        unsafe {
            buffer.write(Self {
                vtable: JsStringVTable {
                    clone: growing_clone,
                    drop: growing_drop,
                    as_str: growing_as_str,
                    code_points: growing_code_points,
                    refcount: growing_refcount,
                    len: 0,
                    kind: JsStringKind::Growing,
                },
                refcount: Cell::new(1),
                used: Cell::new(0),
                capacity,
                latin1,
            });
            JsString::from_ptr(buffer.cast())
        }
    }

    /// The buffer behind a string of this kind.
    fn of(string: &JsString) -> Option<&Self> {
        // SAFETY: The kind says what the pointer points to.
        (string.kind() == JsStringKind::Growing)
            .then(|| unsafe { string.ptr.cast::<Self>().as_ref() })
    }

    fn start(&self) -> *mut u8 {
        // SAFETY: The characters follow the header in the same allocation.
        unsafe { (&raw const *self).add(1).cast_mut().cast() }
    }

    /// Writes `part` behind the characters already here, if it fits.
    fn push(&self, part: JsStr<'_>) -> bool {
        let used = self.used.get();
        if part.len() > self.capacity - used || (self.latin1 && !part.is_latin1()) {
            return false;
        }
        // SAFETY: The part fits, and nothing refers to the characters behind `used`.
        unsafe {
            match part.variant() {
                JsStrVariant::Latin1(part) if self.latin1 => {
                    let end = self.start().add(used);
                    end.copy_from_nonoverlapping(part.as_ptr(), part.len());
                }
                JsStrVariant::Latin1(part) => {
                    #[allow(clippy::cast_ptr_alignment, reason = "allocated with that alignment")]
                    let end = self.start().cast::<u16>().add(used);
                    for (i, unit) in part.iter().enumerate() {
                        end.add(i).write(u16::from(*unit));
                    }
                }
                JsStrVariant::Utf16(part) => {
                    #[allow(clippy::cast_ptr_alignment, reason = "allocated with that alignment")]
                    let end = self.start().cast::<u16>().add(used);
                    end.copy_from_nonoverlapping(part.as_ptr(), part.len());
                }
            }
        }
        self.used.set(used + part.len());
        true
    }

    fn as_str(&self) -> JsStr<'static> {
        let len = self.used.get();
        // SAFETY: That many characters are written, and slices keep the buffer alive.
        unsafe {
            if self.latin1 {
                JsStr::latin1(std::slice::from_raw_parts(self.start(), len))
            } else {
                #[allow(clippy::cast_ptr_alignment, reason = "allocated with that alignment")]
                JsStr::utf16(std::slice::from_raw_parts(self.start().cast(), len))
            }
        }
    }
}

/// The growing buffer `string` is a slice of, with the start and end of the slice in it.
fn tail(string: &JsString) -> Option<(&JsString, usize, usize, &GrowingString)> {
    let (buffer, start, end) = string.slice_of()?;
    Some((buffer, start, end, GrowingString::of(buffer)?))
}

/// `string` followed by `part`, lengthening `string` itself when nothing else can see it.
///
/// Returns `None` when `string` can't grow in place, and the caller appends as usual.
pub(crate) fn append_in_place(string: &JsString, part: JsStr<'_>, most: usize) -> Option<JsString> {
    let (_, _, end, growing) = tail(string)?;
    // Only a slice that nothing else refers to may change, and only the one that ends where the
    // characters written so far end.
    if !string.refcount().is_some_and(|count| count <= most) || end != growing.used.get() {
        return None;
    }
    let len = end.checked_add(part.len())?;
    if len < SHORTEST || !growing.push(part) {
        return None;
    }
    // SAFETY: Nothing else refers to this slice, and the part was written right behind it.
    unsafe { crate::vtable::SliceString::extend(string, len) };
    Some(string.clone())
}

/// `string` followed by `part`, without copying `string` when there's room behind it.
pub(crate) fn append(string: &JsString, part: JsStr<'_>) -> Option<JsString> {
    let Some(len) = string.len().checked_add(part.len()) else {
        alloc_overflow()
    };
    if len < SHORTEST {
        return None;
    }

    let mut capacity = len.saturating_add(SHORTEST);
    let tail = tail(string);
    if let Some((buffer, start, end, growing)) = tail {
        if end == growing.used.get() && growing.push(part) {
            // SAFETY: The part was written right behind the string.
            return Some(unsafe { JsString::slice_unchecked(buffer, start, end + part.len()) });
        }
        // This string is appended to again and again.
        capacity = len.saturating_mul(2);
    }

    let whole = string.as_str();
    let buffer = GrowingString::allocate(capacity, whole.is_latin1() && part.is_latin1());
    let growing = GrowingString::of(&buffer)?;
    let fits = growing.push(whole) && growing.push(part);
    debug_assert!(fits);
    // SAFETY: Both parts were written.
    Some(unsafe { JsString::slice_unchecked(&buffer, 0, len) })
}

fn growing_clone(vtable: NonNull<JsStringVTable>) -> JsString {
    // SAFETY: Only called through the vtable of a string of this kind.
    let this: &GrowingString = unsafe { vtable.cast().as_ref() };
    let Some(strong) = this.refcount.get().checked_add(1) else {
        abort();
    };
    this.refcount.set(strong);
    // SAFETY: The pointer is valid, and the new string is counted.
    unsafe { JsString::from_ptr(vtable) }
}

fn growing_drop(vtable: NonNull<JsStringVTable>) {
    // SAFETY: Only called through the vtable of a string of this kind.
    let this: &GrowingString = unsafe { vtable.cast().as_ref() };
    let Some(strong) = this.refcount.get().checked_sub(1) else {
        abort();
    };
    this.refcount.set(strong);
    if strong == 0
        && let Some(layout) = GrowingString::layout(this.capacity, this.latin1)
    {
        // SAFETY: Allocated with this layout, and nothing refers to it anymore.
        unsafe { dealloc(vtable.as_ptr().cast(), layout) };
    }
}

fn growing_as_str(vtable: NonNull<JsStringVTable>) -> JsStr<'static> {
    // SAFETY: Only called through the vtable of a string of this kind.
    unsafe { vtable.cast::<GrowingString>().as_ref() }.as_str()
}

fn growing_code_points(vtable: NonNull<JsStringVTable>) -> CodePointsIter<'static> {
    CodePointsIter::new(growing_as_str(vtable))
}

#[allow(clippy::unnecessary_wraps, reason = "the vtable's signature")]
fn growing_refcount(vtable: NonNull<JsStringVTable>) -> Option<usize> {
    // SAFETY: Only called through the vtable of a string of this kind.
    Some(unsafe { vtable.cast::<GrowingString>().as_ref() }.refcount.get())
}
