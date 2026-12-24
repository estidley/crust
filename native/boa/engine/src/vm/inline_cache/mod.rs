use arrayvec::ArrayVec;
use itertools::Itertools;
use std::{cell::Cell, fmt};
use thin_vec::ThinVec;

use boa_gc::GcRefCell;
use boa_macros::{Finalize, Trace};

use crate::{
    JsObject, JsString, JsValue,
    object::{
        internal_methods::ORDINARY_INTERNAL_METHODS,
        shape::{
            Shape, WeakShape,
            slot::{Slot, SlotAttributes},
        },
    },
    property::PropertyKey,
};

#[cfg(test)]
mod tests;

pub(crate) const PIC_CAPACITY: usize = 4;

/// A cached shape-to-slot mapping for a polymorphic inline cache.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct CacheEntry {
    /// A weak reference is kept to the shape to avoid the shape preventing deallocation.
    pub(crate) shape: WeakShape,
    /// Where the shape is, or was if it has been deallocated.
    #[unsafe_ignore_trace]
    pub(crate) address: usize,
    #[unsafe_ignore_trace]
    pub(crate) slot: Slot,
}

/// Where a property is that comes from further up than the object's own prototype, as most
/// properties of page elements do.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct Distant {
    shape: Shape,
    /// The prototypes up to the one that has the property.
    way: ThinVec<Step>,
    #[unsafe_ignore_trace]
    slot: Slot,
}

/// A prototype as it was when something was found behind it.
#[derive(Clone, Debug, Trace, Finalize)]
struct Step {
    prototype: JsObject,
    shape: Shape,
    #[unsafe_ignore_trace]
    changes: u32,
}

impl Step {
    fn is_unchanged(&self) -> bool {
        let prototype = self.prototype.borrow();
        let shape = prototype.shape();
        same(shape, &self.shape) && shape.changes() == self.changes
    }
}

/// An inline cache entry for a property access.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct InlineCache {
    /// The property that is accessed.
    pub(crate) name: JsString,

    /// Multiple cached shape-to-slot entries.
    ///
    /// Most code never runs, so this takes no memory before it does.
    pub(crate) entries: GcRefCell<ThinVec<CacheEntry>>,

    /// Whether this access site has seen too many shapes and should no longer be cached.
    #[unsafe_ignore_trace]
    pub(crate) megamorphic: Cell<bool>,

    /// What happened when setting the property added it. Once this is full, nothing more is learned.
    pub(crate) added: GcRefCell<ThinVec<Addition>>,

    /// Properties from further up.
    pub(crate) distant: GcRefCell<ThinVec<Distant>>,

    /// How often this place has looked for a property further up.
    #[unsafe_ignore_trace]
    pub(crate) looked: Cell<u8>,
}

/// How an object changes when a property is added to it. Constructors do this all the time, and
/// always with the same shapes.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct Addition {
    before: Shape,
    after: Shape,
    /// What the object inherits from. None of these had the property.
    parents: ArrayVec<Parent, 4>,
}

#[derive(Clone, Debug, Trace, Finalize)]
struct Parent {
    object: JsObject,
    shape: Shape,
    /// How much it stores. Some objects keep their shape when they get another property.
    #[unsafe_ignore_trace]
    stored: usize,
}

impl Addition {
    /// The shape before adding, if this is an object that others can follow.
    pub(crate) fn before(object: &JsObject) -> Option<Shape> {
        let shape = object.borrow().shape().clone();
        (shape.is_shared() && is_ordinary(object)).then_some(shape)
    }

    /// `inherited` says whether it matters what the object inherits, as setters do.
    fn new(before: Shape, object: &JsObject, name: &PropertyKey, inherited: bool) -> Option<Self> {
        let object = object.borrow();
        let after = object.shape().clone();
        let last = object.properties().storage.len().checked_sub(1)?;
        // A setter may have added something else.
        let added = after.lookup(name)?;
        let plain = SlotAttributes::WRITABLE
            | SlotAttributes::ENUMERABLE
            | SlotAttributes::CONFIGURABLE;
        if !after.is_shared()
            || before.lookup(name).is_some()
            || added.index as usize != last
            || added.attributes != plain
        {
            return None;
        }
        let mut parents = ArrayVec::new();
        let mut next = before.prototype().filter(|_| inherited);
        while let Some(object) = next {
            if !is_ordinary(&object) {
                return None;
            }
            let (shape, stored) = {
                let object = object.borrow();
                (object.shape().clone(), object.properties().storage.len())
            };
            if shape.lookup(name).is_some() {
                return None;
            }
            next = shape.prototype();
            let parent = Parent {
                object,
                shape,
                stored,
            };
            parents.try_push(parent).ok()?;
        }
        Some(Self {
            before,
            after,
            parents,
        })
    }
}

fn same(a: &Shape, b: &Shape) -> bool {
    a.to_addr_usize() == b.to_addr_usize()
}

/// Whether nothing special happens when a property is read or set.
fn reads_ordinarily(object: &JsObject) -> bool {
    std::ptr::fn_addr_eq(object.vtable().__get__, ORDINARY_INTERNAL_METHODS.__get__)
        && is_ordinary(object)
}

/// Whether nothing special happens when a property is set.
fn is_ordinary(object: &JsObject) -> bool {
    let (own, ordinary) = (object.vtable(), &ORDINARY_INTERNAL_METHODS);
    std::ptr::fn_addr_eq(own.__set__, ordinary.__set__)
        && std::ptr::fn_addr_eq(own.__get_own_property__, ordinary.__get_own_property__)
        && std::ptr::fn_addr_eq(own.__define_own_property__, ordinary.__define_own_property__)
        && std::ptr::fn_addr_eq(own.__get_prototype_of__, ordinary.__get_prototype_of__)
}

impl fmt::Display for InlineCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "(name:{} entries:", self.name.display_escaped())?;

        if self.megamorphic.get() {
            return write!(f, "(megamorphic))");
        }

        let entries = self.entries.borrow();
        let entries = entries.iter().map(|e| e.shape.to_addr_usize()).format(", ");

        write!(f, "({entries:#x}))")
    }
}

impl InlineCache {
    pub(crate) fn new(name: JsString) -> Self {
        Self {
            name,
            entries: GcRefCell::new(ThinVec::new()),
            megamorphic: Cell::new(false),
            added: GcRefCell::new(ThinVec::new()),
            distant: GcRefCell::default(),
            looked: Cell::new(0),
        }
    }

    /// Whether there's space to remember more.
    pub(crate) fn learns(&self) -> bool {
        self.added.borrow().len() < PIC_CAPACITY
    }

    /// Remembers what adding the property did to an object.
    #[cold]
    pub(crate) fn learn(&self, before: Shape, object: &JsObject, name: &PropertyKey) {
        self.remember(Addition::new(before, object, name, true));
    }

    /// Remembers what defining the property did to an object, whatever it inherits.
    #[cold]
    pub(crate) fn learn_definition(&self, before: Shape, object: &JsObject, name: &PropertyKey) {
        self.remember(Addition::new(before, object, name, false));
    }

    fn remember(&self, new: Option<Addition>) {
        if let Some(new) = new {
            let mut added = self.added.borrow_mut();
            added.retain(|old| !same(&old.before, &new.before));
            if added.len() < PIC_CAPACITY {
                added.reserve_exact(1);
                added.push(new);
            }
        }
    }

    /// Adds the property the same way as the last time. Returns `false` if it can't.
    #[inline]
    pub(crate) fn add(&self, object: &JsObject, value: &JsValue) -> bool {
        let added = self.added.borrow();
        let known = {
            let object = object.borrow();
            added
                .iter()
                .find(|added| object.extensible && same(object.shape(), &added.before))
        };
        let Some(added) = known else {
            return false;
        };
        let unchanged = |parent: &Parent| {
            let object = parent.object.borrow();
            same(object.shape(), &parent.shape) && object.properties().storage.len() == parent.stored
        };
        if !is_ordinary(object) || !added.parents.iter().all(unchanged) {
            return false;
        }
        let mut object = object.borrow_mut();
        let properties = object.properties_mut();
        properties.shape = added.after.clone();
        properties.storage.push(value.clone());
        true
    }

    pub(crate) fn set(&self, shape: &Shape, slot: Slot) {
        if self.megamorphic.get() {
            return;
        }

        let mut entries = self.entries.borrow_mut();

        // Make space by forgetting shapes that are gone.
        if entries.len() == PIC_CAPACITY {
            entries.retain(|entry| entry.shape.is_alive());
        }

        if entries.len() == PIC_CAPACITY {
            // Polymorphic cache is full, transition to megamorphic.
            self.megamorphic.set(true);
            *entries = ThinVec::new();
            return;
        }
        if entries.is_empty() {
            // Most places only ever see one shape.
            entries.reserve_exact(1);
        }
        entries.push(CacheEntry {
            shape: shape.into(),
            address: shape.to_addr_usize(),
            slot,
        });
    }

    /// Remembers where an object gets the property from, if that's further up than its prototype.
    pub(crate) fn look_further(&self, object: &JsObject, name: &PropertyKey) {
        /// Prototypes change while a page starts, and what was found is forgotten then.
        const MOST_LOOKS: u8 = 32;
        const LONGEST_WAY: usize = 8;

        let looked = self.looked.get();
        if looked == MOST_LOOKS || self.distant.borrow().len() == PIC_CAPACITY {
            return;
        }
        self.looked.set(looked + 1);
        let shape = object.borrow().shape().clone();
        // Such a shape belongs to one object only, and changes all the time.
        if shape.is_unique() || !reads_ordinarily(object) || shape.lookup(name).is_some() {
            return;
        }
        let mut way = ThinVec::new();
        let mut next = shape.prototype();
        while let Some(prototype) = next {
            if way.len() == LONGEST_WAY || !reads_ordinarily(&prototype) {
                return;
            }
            let its = prototype.borrow().shape().clone();
            let found = its.lookup(name);
            next = its.prototype();
            way.push(Step {
                prototype,
                changes: its.changes(),
                shape: its,
            });
            if let Some(slot) = found {
                if way.len() > 1 {
                    let mut distant = self.distant.borrow_mut();
                    distant.push(Distant { shape, way, slot });
                }
                return;
            }
        }
    }

    /// What an object of this shape gets from further up, if that's known: the value or the getter,
    /// or the setter.
    pub(crate) fn distant(&self, shape: &Shape, setter: bool) -> Option<(JsValue, Slot)> {
        let all = self.distant.borrow();
        let at = all.iter().position(|known| same(&known.shape, shape))?;
        let known = &all[at];
        if setter && !known.slot.attributes.has_set() {
            return None;
        }
        if known.way.iter().all(Step::is_unchanged) {
            let last = known.way.last()?.prototype.borrow();
            let place = known.slot.index as usize + usize::from(setter);
            return Some((last.properties().storage[place].clone(), known.slot));
        }
        drop(all);
        self.distant.borrow_mut().swap_remove(at);
        None
    }

    /// Returns the cached slot for a shape.
    #[inline]
    pub(crate) fn slot(&self, shape: &Shape) -> Option<Slot> {
        let address = shape.to_addr_usize();
        self.entries
            .borrow()
            .iter()
            .find(|entry| entry.address == address && entry.shape.is_alive())
            .map(|entry| entry.slot)
    }

    /// Returns the cached `(Shape, Slot)` if a matching shape exists in the inline cache.
    ///
    /// Opportunistically cleans up stale weak shape references during lookup.
    pub(crate) fn get(&self, shape: &Shape) -> Option<(Shape, Slot)> {
        if self.megamorphic.get() {
            return None;
        }

        let mut entries = self.entries.borrow_mut();
        let mut i = 0;
        let mut result = None;
        let shape_addr = shape.to_addr_usize();

        while i < entries.len() {
            if let Some(upgraded) = entries[i].shape.upgrade() {
                if upgraded.to_addr_usize() == shape_addr {
                    result = Some((upgraded, entries[i].slot));
                    break;
                }
                i += 1;
            } else {
                // Opportunistically clean up stale weak shapes.
                entries.swap_remove(i);
            }
        }

        result
    }
}
