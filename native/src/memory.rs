//! A memory allocator for programs that need many small pieces for a short time.
//!
//! Every thread keeps freed pieces in lists by size and hands them out again without locking.
//! Threads that free more than they need give some to a shared store, where others look before
//! asking the system. Large pieces always come from the system.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    ptr::{self, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};

/// Sizes are rounded up to multiples of this.
const STEP: usize = 16;
/// The largest size that is kept in lists. With more, memory that pages needed for a moment adds up.
const LARGEST: usize = 160;
const SIZES: usize = LARGEST / STEP;
/// How much to get from the system at once.
const CHUNK: usize = 64 * 1024;
/// How much freed memory of one size a thread keeps before giving it away.
const KEPT: usize = 64 * 1024;

pub struct Memory;

/// Let active tabs reuse a sleeping page thread's free lists.
pub fn share_unused() {
    LOCAL.with(Local::give_all);
}

/// A freed piece. Its memory holds the list it's in.
struct Piece {
    next: *mut Piece,
    /// In the first piece of a list in the shared store: the next list.
    next_list: *mut Piece,
}

#[derive(Clone, Copy)]
struct List {
    first: *mut Piece,
    pieces: usize,
}

const EMPTY: List = List {
    first: null_mut(),
    pieces: 0,
};

struct Local {
    lists: [Cell<List>; SIZES],
    /// Memory that was never used.
    fresh: Cell<*mut u8>,
    left: Cell<usize>,
}

thread_local! {
    // This isn't dropped, so it also works for what runs after `Leaving`.
    static LOCAL: Local = const {
        Local {
            lists: [const { Cell::new(EMPTY) }; SIZES],
            fresh: Cell::new(null_mut()),
            left: Cell::new(0),
        }
    };
}

/// Gives the lists of a thread to the others when it ends.
struct Leaving;

impl Drop for Leaving {
    fn drop(&mut self) {
        LOCAL.with(Local::give_all);
    }
}

thread_local!(static LEAVING: Leaving = const { Leaving });

/// The lists of one size that threads gave away.
struct Store {
    locked: AtomicBool,
    lists: Cell<*mut Piece>,
}

// SAFETY: The lists are only used while `locked` is held, and nothing else refers to their pieces.
unsafe impl Sync for Store {}

static STORES: [Store; SIZES] = [const {
    Store {
        locked: AtomicBool::new(false),
        lists: Cell::new(null_mut()),
    }
}; SIZES];

impl Store {
    fn with<T>(&self, use_lists: impl FnOnce(&Cell<*mut Piece>) -> T) -> T {
        while self.locked.swap(true, Ordering::Acquire) {
            std::hint::spin_loop();
        }
        let result = use_lists(&self.lists);
        self.locked.store(false, Ordering::Release);
        result
    }

    fn give(&self, list: *mut Piece) {
        // SAFETY: The caller hands over the list, whose pieces are large enough for both fields.
        self.with(|lists| unsafe { (*list).next_list = lists.replace(list) });
    }

    fn take(&self) -> *mut Piece {
        self.with(|lists| {
            let list = lists.get();
            if !list.is_null() {
                // SAFETY: Every list in the store starts with a piece.
                lists.set(unsafe { (*list).next_list });
            }
            list
        })
    }
}

fn length(mut list: *mut Piece) -> usize {
    let mut pieces = 0;
    while !list.is_null() {
        pieces += 1;
        // SAFETY: Every list ends with null.
        list = unsafe { (*list).next };
    }
    pieces
}

/// Which list a layout belongs to.
#[inline(always)]
fn size_of(layout: Layout) -> Option<usize> {
    (layout.size() <= LARGEST && layout.align() <= STEP && layout.size() > 0)
        .then(|| (layout.size() - 1) / STEP)
}

impl Local {
    #[inline(always)]
    fn take(&self, size: usize) -> *mut u8 {
        let cell = &self.lists[size];
        let list = cell.get();
        if list.first.is_null() {
            return self.take_fresh(size);
        }
        // SAFETY: Pieces in the lists are free, and hold the next one.
        let next = unsafe { (*list.first).next };
        cell.set(List {
            first: next,
            pieces: list.pieces.wrapping_sub(1),
        });
        list.first.cast()
    }

    #[inline(always)]
    fn give(&self, size: usize, piece: *mut u8) {
        let cell = &self.lists[size];
        let mut list = cell.get();
        let piece = piece.cast::<Piece>();
        if list.pieces >= KEPT / ((size + 1) * STEP) {
            list = self.give_away(size, list);
        }
        // SAFETY: The caller doesn't use the piece anymore, and it's at least `STEP` large.
        unsafe { (*piece).next = list.first };
        cell.set(List {
            first: piece,
            pieces: list.pieces + 1,
        });
    }

    #[cold]
    #[inline(never)]
    fn give_away(&self, size: usize, list: List) -> List {
        STORES[size].give(list.first);
        EMPTY
    }

    #[cold]
    #[inline(never)]
    fn take_fresh(&self, size: usize) -> *mut u8 {
        let bytes = (size + 1) * STEP;
        if self.left.get() < bytes {
            let list = STORES[size].take();
            if !list.is_null() {
                self.lists[size].set(List {
                    first: list,
                    pieces: length(list),
                });
                return self.take(size);
            }
            // SAFETY: The size isn't 0, and the alignment is a power of two.
            let chunk = unsafe { System.alloc(Layout::from_size_align_unchecked(CHUNK, STEP)) };
            if chunk.is_null() {
                return chunk;
            }
            // It fails while the thread ends, which is fine.
            let _ = LEAVING.try_with(|_| ());
            self.keep_rest();
            self.fresh.set(chunk);
            self.left.set(CHUNK);
        }
        let piece = self.fresh.get();
        // SAFETY: There are at least `bytes` left.
        self.fresh.set(unsafe { piece.add(bytes) });
        self.left.set(self.left.get() - bytes);
        piece
    }

    #[cold]
    fn give_all(&self) {
        self.keep_rest();
        for (list, store) in self.lists.iter().zip(&STORES) {
            let list = list.replace(EMPTY);
            if !list.first.is_null() {
                store.give(list.first);
            }
        }
    }

    /// Puts what is left of a chunk in lists.
    fn keep_rest(&self) {
        let mut steps = self.left.replace(0) / STEP;
        let mut fresh = self.fresh.get();
        while steps > 0 {
            let size = steps.min(SIZES);
            self.give(size - 1, fresh);
            // SAFETY: This much was left.
            fresh = unsafe { fresh.add(size * STEP) };
            steps -= size;
        }
    }
}

// SAFETY: Small pieces are at least as large as their layout asks and aligned to `STEP`, and are
// in one list at most. Everything else is passed on to the system.
unsafe impl GlobalAlloc for Memory {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match size_of(layout) {
            Some(size) => LOCAL.with(|local| local.take(size)),
            // SAFETY: The caller keeps the promises.
            None => unsafe { System.alloc(layout) },
        }
    }

    #[inline]
    unsafe fn dealloc(&self, piece: *mut u8, layout: Layout) {
        match size_of(layout) {
            Some(size) => LOCAL.with(|local| local.give(size, piece)),
            // SAFETY: The caller keeps the promises, and the piece came from the system.
            None => unsafe { System.dealloc(piece, layout) },
        }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        match size_of(layout) {
            Some(size) => {
                let piece = LOCAL.with(|local| local.take(size));
                if !piece.is_null() {
                    // SAFETY: The piece is at least this large.
                    unsafe { piece.write_bytes(0, layout.size()) };
                }
                piece
            }
            // SAFETY: The caller keeps the promises.
            None => unsafe { System.alloc_zeroed(layout) },
        }
    }

    #[inline]
    unsafe fn realloc(&self, piece: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: The caller promises that the size is fine for this alignment.
        let wanted = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        match (size_of(layout), size_of(wanted)) {
            (None, None) => unsafe { System.realloc(piece, layout, size) },
            (Some(old), Some(new)) if old == new => piece,
            _ => {
                // SAFETY: Both are valid, and don't overlap because `piece` is still in use.
                unsafe {
                    let other = self.alloc(wanted);
                    if !other.is_null() {
                        ptr::copy_nonoverlapping(piece, other, layout.size().min(size));
                        self.dealloc(piece, layout);
                    }
                    other
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_are_separate() {
        let mut pieces = Vec::new();
        for round in 0..3 {
            for size in 1..1200_usize {
                let layout = Layout::from_size_align(size, 8).unwrap();
                let piece = unsafe { Memory.alloc(layout) };
                assert!(piece.addr().is_multiple_of(STEP));
                unsafe { piece.write_bytes(size as u8, size) };
                pieces.push((piece, layout));
            }
            for (piece, layout) in pieces.drain(..) {
                let bytes = unsafe { std::slice::from_raw_parts(piece, layout.size()) };
                assert!(
                    bytes.iter().all(|byte| *byte == layout.size() as u8),
                    "{round}"
                );
                unsafe { Memory.dealloc(piece, layout) };
            }
        }
    }

    #[test]
    fn growing_keeps_what_was_there() {
        let mut layout = Layout::from_size_align(1, 1).unwrap();
        let mut piece = unsafe { Memory.alloc(layout) };
        unsafe { piece.write(7) };
        for size in 2..3000 {
            piece = unsafe { Memory.realloc(piece, layout, size) };
            layout = Layout::from_size_align(size, 1).unwrap();
            unsafe { piece.add(size - 1).write((size * 7) as u8) };
        }
        for i in 0..layout.size() {
            assert_eq!(unsafe { *piece.add(i) }, ((i + 1) * 7) as u8);
        }
        unsafe { Memory.dealloc(piece, layout) };
    }

    #[test]
    fn threads_share() {
        let layout = Layout::from_size_align(48, 16).unwrap();
        let (send, receive) = std::sync::mpsc::sync_channel::<usize>(1000);
        let free = std::thread::spawn(move || {
            for piece in receive {
                let piece = ptr::with_exposed_provenance_mut::<u8>(piece);
                assert_eq!(unsafe { *piece }, 5);
                unsafe { Memory.dealloc(piece, layout) };
            }
        });
        for _ in 0..200_000 {
            let piece = unsafe { Memory.alloc(layout) };
            unsafe { piece.write(5) };
            send.send(piece.expose_provenance()).unwrap();
        }
        drop(send);
        free.join().unwrap();
    }

    #[test]
    fn ended_threads_leave_their_memory() {
        // Stay below `KEPT` so pieces only reach the shared store when the thread ends.
        let layout = Layout::from_size_align(LARGEST - STEP, 8).unwrap();
        let count = 300;
        let round = || {
            std::thread::spawn(move || {
                let pieces: Vec<_> = (0..count)
                    .map(|_| unsafe { Memory.alloc(layout) }.expose_provenance())
                    .collect();
                for piece in &pieces {
                    let piece = ptr::with_exposed_provenance_mut(*piece);
                    unsafe { Memory.dealloc(piece, layout) };
                }
                pieces
            })
            .join()
            .unwrap()
        };
        let mut seen = std::collections::HashSet::new();
        let mut reused = 0;
        for _ in 0..16 {
            let pieces = round();
            reused = pieces.iter().filter(|piece| seen.contains(*piece)).count();
            if reused > 250 {
                break;
            }
            seen.extend(pieces);
        }
        assert!(reused > 250, "only reused {reused} of {count} pieces");
    }
}
