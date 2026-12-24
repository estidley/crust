//! Loading things into the processor's cache before they are needed.
//!
//! A collection visits everything there is. The things lie all over the memory, so most of the
//! time goes into waiting for them, one after another. If the processor hears early what comes
//! next, it loads several at once.

use std::{cell::Cell, ptr::NonNull};

use crate::internals::GcHeader;

/// How many things are on their way at the same time.
pub(crate) const AHEAD: usize = 12;

/// Starts loading what is at `place`. Any address will do, a wrong one is ignored.
#[inline(always)]
#[allow(clippy::inline_always)]
pub(crate) fn fetch<T: ?Sized>(place: NonNull<T>) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: This only is a hint, which never reads or writes anything the program can see.
    unsafe {
        use std::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        _mm_prefetch::<_MM_HINT_T0>(place.as_ptr().cast::<i8>().cast_const());
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = place;
}

/// Goes through `list` in order, and loads what comes next on the way.
#[inline]
pub(crate) fn each<T: ?Sized>(list: &[NonNull<T>], mut visit: impl FnMut(NonNull<T>)) {
    for (index, node) in list.iter().enumerate() {
        if let Some(next) = list.get(index + AHEAD) {
            fetch(*next);
        }
        visit(*node);
    }
}

/// Headers that are being loaded, to change their counts once they are there.
struct Waiting {
    headers: [Cell<Option<NonNull<GcHeader>>>; AHEAD],
    next: Cell<usize>,
}

thread_local!(static WAITING: Waiting = const {
    Waiting {
        headers: [const { Cell::new(None) }; AHEAD],
        next: Cell::new(0),
    }
});

/// Does `change` to `header` once it is loaded, at the latest when [`finish`] is called.
///
/// # Safety
///
/// The header has to stay valid until then, and all changes up to then have to be the same.
#[inline]
pub(crate) unsafe fn change_later(header: NonNull<GcHeader>, change: impl Fn(&GcHeader)) {
    fetch(header);
    WAITING.with(|waiting| {
        let index = waiting.next.get();
        waiting.next.set((index + 1) % AHEAD);
        if let Some(loaded) = waiting.headers[index].replace(Some(header)) {
            // SAFETY: The caller of the call that put it there promised that it stays valid.
            change(unsafe { loaded.as_ref() });
        }
    });
}

/// Does `change` to all headers that still wait for it.
pub(crate) fn finish(change: impl Fn(&GcHeader)) {
    WAITING.with(|waiting| {
        for header in &waiting.headers {
            if let Some(loaded) = header.take() {
                // SAFETY: See `change_later`, whose callers promise that it still is valid.
                change(unsafe { loaded.as_ref() });
            }
        }
    });
}
