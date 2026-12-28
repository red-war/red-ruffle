//! What small methods return for an object, see `avm2::formula`
//!
//! Many methods without any parameters are called over and over for the same objects, although what
//! they rely on rarely changes. It takes less time to remember what they have returned than to work
//! it out again. Unlike what's in `avm2::memo`, that's even the case for methods that don't do much,
//! as the object itself knows about its results. It also takes some memory, though. That's why it
//! only gets done for objects that a method has been called for several times.

use super::Formula;
use super::table::Columns;
use crate::avm2::memo::Readers;
use crate::avm2::object::{Object, TObject};
use crate::avm2::value::Value;

use gc_arena::barrier::unlock;
use gc_arena::lock::RefLock;
use gc_arena::{Collect, Gc, Mutation};
use std::cell::Cell;

/// The most methods to keep results of for the same object.
const MAX_RESULTS: usize = 8;

/// After how many times that a result has been kept to look at how often that has been of use.
const FILLS_PER_REVIEW: u16 = 16;

/// How often each result has to be of use on average.
const MIN_USES: u16 = 3;

/// The results for a single object.
#[derive(Collect)]
#[collect(no_drop)]
pub struct OwnResults<'gc> {
    /// Has a bit set for each of the results that are still right.
    known: Cell<Columns>,

    list: RefLock<Vec<OwnResult<'gc>>>,
}

#[derive(Collect)]
#[collect(no_drop)]
struct OwnResult<'gc> {
    formula: Gc<'gc, Formula<'gc>>,
    value: Value<'gc>,

    /// How often it has been kept and used since the last review.
    fills: Cell<u16>,
    uses: Cell<u16>,

    /// Set if it changes too often.
    is_useless: Cell<bool>,
}

/// What there is about a method.
pub enum Found<'gc> {
    Value(Value<'gc>),

    /// There's a place for the result, but it isn't known at the moment.
    Place(u8),

    /// It's better to work it out each time.
    Useless,
    Nothing,
}

impl<'gc> OwnResults<'gc> {
    pub fn new() -> Self {
        Self {
            known: Cell::new(0),
            list: Default::default(),
        }
    }

    #[inline(always)]
    pub fn find(object: Object<'gc>, formula: Gc<'gc, Formula<'gc>>) -> Found<'gc> {
        match object.base().readers().and_then(|r| r.own_results()) {
            Some(results) => results.find_formula(formula),
            None => Found::Nothing,
        }
    }

    #[inline]
    fn find_formula(&self, formula: Gc<'gc, Formula<'gc>>) -> Found<'gc> {
        let list = self.list.borrow();
        let is_wanted = |result: &OwnResult<'gc>| Gc::ptr_eq(result.formula, formula);
        let Some(index) = list.iter().position(is_wanted) else {
            return if list.len() < MAX_RESULTS {
                Found::Nothing
            } else {
                Found::Useless
            };
        };

        let result = &list[index];
        if self.known.get() >> index & 1 != 0 {
            result.uses.set(result.uses.get().saturating_add(1));
            Found::Value(result.value)
        } else if result.is_useless.get() {
            Found::Useless
        } else {
            Found::Place(index as u8)
        }
    }

    /// Makes a place for a result.
    pub fn add(object: Object<'gc>, formula: Gc<'gc, Formula<'gc>>, mc: &Mutation<'gc>) -> u8 {
        let results = Readers::own_results_or_new(object, mc);
        let mut list = unlock!(Gc::write(mc, results), OwnResults, list).borrow_mut();
        list.push(OwnResult {
            formula,
            value: Value::Undefined,
            fills: Cell::new(0),
            uses: Cell::new(0),
            is_useless: Cell::new(false),
        });
        (list.len() - 1) as u8
    }

    /// Keeps a result until something changes in the given parts of objects. It's `None` if that
    /// isn't possible.
    pub fn keep(object: Object<'gc>, index: u8, value: Option<Value<'gc>>, mc: &Mutation<'gc>) {
        let results = Readers::own_results_or_new(object, mc);
        let mut list = unlock!(Gc::write(mc, results), OwnResults, list).borrow_mut();
        let result = &mut list[index as usize];
        let Some(value) = value else {
            result.is_useless.set(true);
            return;
        };

        result.fills.set(result.fills.get() + 1);
        if result.fills.get() >= FILLS_PER_REVIEW {
            let uses = result.uses.replace(0);
            if uses < result.fills.replace(0) * MIN_USES {
                result.is_useless.set(true);
                return;
            }
        }
        result.value = value;
        results.known.set(results.known.get() | 1 << index);
    }

    /// The method might never be called again. Don't keep its old return value alive until then.
    pub fn forget(this: Gc<'gc, Self>, results: Columns, mc: &Mutation<'gc>) {
        let mut forgotten = this.known.get() & results;
        if forgotten == 0 {
            return;
        }
        this.known.set(this.known.get() & !forgotten);
        let mut list = unlock!(Gc::write(mc, this), OwnResults, list).borrow_mut();
        while forgotten != 0 {
            list[forgotten.trailing_zeros() as usize].value = Value::Undefined;
            forgotten &= forgotten - 1;
        }
    }
}

/// Finds out which methods get called several times for the same object, without having to remember
/// all of them.
#[derive(Collect)]
#[collect(require_static)]
pub struct Candidates {
    /// Each has some bits of a hash of the object and the method, along with the number of calls.
    counts: Box<[Cell<u32>]>,
}

/// The bits for the number of calls.
const COUNT_BITS: u32 = 4;

impl Candidates {
    const LENGTH: usize = 1 << 15;

    pub fn new() -> Self {
        Self {
            counts: Default::default(),
        }
    }

    /// Takes note of a call. Returns whether there have been enough of them.
    pub fn note_call(&mut self, object: *const (), method: *const (), min_calls: u32) -> bool {
        if min_calls <= 1 {
            return true;
        }
        if self.counts.is_empty() {
            self.counts = (0..Self::LENGTH).map(|_| Cell::new(0)).collect();
        }

        let hash = (object as u64 ^ (method as u64).rotate_left(23)) >> 3;
        let hash = hash.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let place = &self.counts[(hash >> 49) as usize];
        let tag = (hash as u32) << COUNT_BITS;
        let old = place.get();
        let is_the_same = old >> COUNT_BITS == tag >> COUNT_BITS;
        let count = if is_the_same {
            (old & ((1 << COUNT_BITS) - 1)) + 1
        } else {
            1
        };
        if count >= min_calls {
            place.set(0);
            return true;
        }
        place.set(tag | count);
        false
    }
}
