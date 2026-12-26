//! Loops that look for certain elements of a list
//!
//! Many games keep their data in long lists, and have functions that go through all of the elements
//! to find those with a certain number. `optimizer::searches` recognizes such loops. All that they
//! do with the other elements is to skip them, which can be done at once.
//!
//! When a loop goes through the same list over and over, the list gets an [`Index`] that tells
//! where the elements with each of the numbers are. Like the results in `avm2::memo`, that's only
//! valid until something changes that it relies on.

use crate::avm2::Class;
use crate::avm2::memo::{Part, Readers, Results};
use crate::avm2::object::{Object, TObject, VectorObject, VectorObjectWeak};
use crate::avm2::value::Value;

use gc_arena::barrier::{field, unlock};
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, GcWeak, Mutation};
use std::cell::Cell;
use std::fmt;

/// There's no use in having an index for less elements than that.
const MIN_LENGTH: usize = 32;

/// Each of the elements needs a bit of memory for this.
const MAX_LENGTH: usize = 1 << 15;

/// How many times a loop has to have gone through a list before that gets an index.
const MIN_PASSES: usize = 16;

/// What a loop looks for.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Search<'gc> {
    pub object_register: u32,
    pub index_register: u32,

    /// Where the loop puts each element.
    pub element_register: u32,

    /// What the elements are coerced to. It has the slot.
    pub class: Class<'gc>,

    /// The slot of the elements that gets compared, and what with.
    pub slot: usize,
    pub wanted: Wanted<'gc>,

    /// Whether the loop does nothing with the elements where they are equal, instead of those
    /// where they aren't.
    pub skips_equal: bool,

    pub indexing: Indexing<'gc>,
}

impl fmt::Debug for Search<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Search")
            .field("object_register", &self.object_register)
            .field("index_register", &self.index_register)
            .field("element_register", &self.element_register)
            .field("slot", &self.slot)
            .field("wanted", &self.wanted)
            .field("skips_equal", &self.skips_equal)
            .finish()
    }
}

#[derive(Clone, Copy, Collect, Debug)]
#[collect(no_drop)]
pub enum Wanted<'gc> {
    /// The value of this local register.
    Local(u32),
    Constant(Value<'gc>),
}

/// Finds out whether it's worth it to have an index.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Indexing<'gc> {
    index: Lock<Option<Gc<'gc, Index<'gc>>>>,

    /// How many elements the loop has skipped one by one since the last attempt.
    skipped: Cell<usize>,

    /// This gets more each time, in case that the lists don't stay the same for long.
    min_passes: Cell<usize>,
}

impl Indexing<'_> {
    pub fn new() -> Self {
        Self {
            index: Lock::new(None),
            skipped: Cell::new(0),
            min_passes: Cell::new(MIN_PASSES),
        }
    }
}

/// Where the elements of a vector are, going by the numbers in one of their slots.
#[derive(Collect)]
#[collect(no_drop)]
struct Index<'gc> {
    vector: VectorObjectWeak<'gc>,

    /// Stands for what the index relies on, and gets invalid as soon as that changes.
    validity: Gc<'gc, Results<'gc>>,

    /// Each of the numbers along with the position of its element, in order.
    positions: Box<[(i32, u32)]>,
}

impl<'gc> Index<'gc> {
    /// Returns `None` if there's something else than numbers.
    fn new(
        search: &Search<'gc>,
        vector: VectorObject<'gc>,
        mc: &Mutation<'gc>,
    ) -> Option<Gc<'gc, Self>> {
        let elements = vector.storage();
        let number_of = |element: &Value<'gc>| {
            let Value::Object(element) = element else {
                return None;
            };
            let is_expected = element.instance_class().has_class_in_chain(search.class);
            match element.base().get_slot(search.slot) {
                Value::Integer(number) if is_expected => Some(number),
                _ => None,
            }
        };
        let numbers = elements.storage().iter().map(number_of);
        let positions = numbers
            .enumerate()
            .map(|(position, number)| Some((number?, position as u32)));
        let mut positions = positions.collect::<Option<Box<[_]>>>()?;
        positions.sort_unstable();

        let validity = Results::for_index(mc);
        Readers::let_know(vector.into(), Part::CONTENTS, validity, mc);
        for element in elements.storage() {
            if let Value::Object(element) = element {
                Readers::let_know(*element, Part::slot(search.slot), validity, mc);
            }
        }

        let vector = VectorObjectWeak(Gc::downgrade(vector.0));
        Some(Gc::new(
            mc,
            Self {
                vector,
                validity,
                positions,
            },
        ))
    }

    fn is_valid_for(&self, vector: VectorObject<'gc>) -> bool {
        self.validity.is_valid() && GcWeak::ptr_eq(self.vector.0, Gc::downgrade(vector.0))
    }

    /// Returns the position of the first element with this number that isn't before `start`.
    fn find(&self, number: i32, start: usize) -> Option<usize> {
        let next = (self.positions).partition_point(|entry| *entry < (number, start as u32));
        let (found, position) = *self.positions.get(next)?;
        (found == number).then_some(position as usize)
    }
}

impl<'gc> Search<'gc> {
    /// Returns how many elements from `start` on the loop does nothing with, along with the last
    /// one of them. There can be more, as everything out of the ordinary is left to the loop. That
    /// could be an error, for example.
    pub fn count_skipped(
        this: Gc<'gc, Self>,
        list: Object<'gc>,
        start: usize,
        wanted: Value<'gc>,
        mc: &Mutation<'gc>,
    ) -> Option<(usize, Value<'gc>)> {
        match list {
            Object::VectorObject(vector) => {
                let elements = vector.storage();
                let elements = elements.storage();
                let count = match this.find_with_index(vector, start, wanted) {
                    Some(position) => position.unwrap_or(elements.len()).saturating_sub(start),
                    None => {
                        let count = this.count_one_by_one(elements.get(start..)?, wanted);
                        this.note_skipped(count);
                        count
                    }
                };
                Self::make_index_if_useful(this, vector, elements.len(), wanted, mc);
                let last = start + count.checked_sub(1)?;
                Some((count, elements[last]))
            }
            Object::ArrayObject(array) => {
                let elements = array.storage();
                let elements = elements.as_dense()?.get(start..)?;
                let is_skipped = |element: &&Option<Value<'gc>>| {
                    element.is_some_and(|element| this.count_one_by_one(&[element], wanted) == 1)
                };
                let count = elements.iter().take_while(is_skipped).count();
                Some((count, elements[count.checked_sub(1)?]?))
            }
            _ => None,
        }
    }

    fn count_one_by_one(&self, elements: &[Value<'gc>], wanted: Value<'gc>) -> usize {
        let (slot, skips_equal) = (self.slot, self.skips_equal);
        let mut known_class = self.class;
        let is_skipped = |element: &&Value<'gc>| {
            let Value::Object(element) = element else {
                return false;
            };
            let element = element.base();
            let class = element.instance_class();
            if class != known_class {
                if !class.has_class_in_chain(self.class) {
                    return false;
                }
                known_class = class;
            }
            element.get_slot(slot).simple_eq(wanted) == Some(skips_equal)
        };
        elements.iter().take_while(is_skipped).count()
    }

    /// Returns `None` if there's no index that could be used, and `Some(None)` if there's no
    /// element that is wanted.
    fn find_with_index(
        &self,
        vector: VectorObject<'gc>,
        start: usize,
        wanted: Value<'gc>,
    ) -> Option<Option<usize>> {
        let index = self.indexing.index.get()?;
        match wanted {
            Value::Integer(number) if index.is_valid_for(vector) => Some(index.find(number, start)),
            _ => None,
        }
    }

    fn note_skipped(&self, count: usize) {
        let skipped = &self.indexing.skipped;
        skipped.set(skipped.get().saturating_add(count));
    }

    fn make_index_if_useful(
        this: Gc<'gc, Self>,
        vector: VectorObject<'gc>,
        length: usize,
        wanted: Value<'gc>,
        mc: &Mutation<'gc>,
    ) {
        let indexing = &this.indexing;
        let min_passes = indexing.min_passes.get();
        if indexing.skipped.get() <= length.saturating_mul(min_passes)
            || !(MIN_LENGTH..=MAX_LENGTH).contains(&length)
            || this.skips_equal
            || !matches!(wanted, Value::Integer(_))
        {
            return;
        }

        indexing.skipped.set(0);
        indexing.min_passes.set(min_passes.saturating_mul(2));
        if let Some(old) = indexing.index.get() {
            // The elements don't have to know about this one any more
            Results::invalidate(old.validity, mc);
        }
        let index = Index::new(&this, vector, mc);
        let indexing = field!(Gc::write(mc, this), Search, indexing);
        unlock!(indexing, Indexing, index).set(index);
    }
}
