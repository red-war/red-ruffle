//! What's known about the elements of lists, see `avm2::formula`
//!
//! Loops often go through the same lists over and over, for example when each unit of an army looks
//! for the closest enemy. Most of what the formula of such a loop needs only depends on the element
//! itself. That gets kept in a [`Row`] for each element, with a column for each of the expressions
//! that something else depends on.
//!
//! Like the results in `avm2::memo`, a column of a row gets forgotten as soon as something changes
//! that it relies on. The objects that have been read from know about that, see `Readers`.

use crate::avm2::object::Object;
use crate::avm2::value::{Value, ValueKey};

use fnv::FnvHashMap;
use gc_arena::barrier::{field, unlock};
use gc_arena::lock::{Lock, RefLock};
use gc_arena::{Collect, Gc, Mutation};
use std::cell::Cell;

/// Has a bit for each of the columns.
pub type Columns = u32;

/// The most columns that can have something else than `true` or `false` in them.
pub const MAX_VALUES: usize = 12;

/// The most rows of a table.
const MAX_ROWS: usize = 1 << 13;

/// What a column is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Collect)]
#[collect(require_static)]
pub enum Column {
    /// Either `true` or `false`.
    Condition,

    /// Any value. This is where it's in `Row::values`.
    Value(u8),
}

/// What's known about an element.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Row<'gc> {
    /// `None` if nobody needs this row any more.
    element: Lock<Option<Object<'gc>>>,

    known: Cell<Columns>,

    /// The columns that are `true`. It's never set for those that aren't conditions.
    truths: Cell<Columns>,

    values: [Lock<Value<'gc>>; MAX_VALUES],
}

impl<'gc> Row<'gc> {
    fn new(element: Object<'gc>) -> Self {
        Self {
            element: Lock::new(Some(element)),
            known: Cell::new(0),
            truths: Cell::new(0),
            values: std::array::from_fn(|_| Lock::new(Value::Undefined)),
        }
    }

    #[inline(always)]
    fn is_for(&self, element: Object<'gc>) -> bool {
        (self.element.get()).is_some_and(|this| Object::ptr_eq(this, element))
    }

    pub fn is_needed(&self) -> bool {
        self.element.get().is_some()
    }

    #[inline(always)]
    pub fn known(&self) -> Columns {
        self.known.get()
    }

    #[inline(always)]
    pub fn truths(&self, columns: Columns) -> Columns {
        self.truths.get() & columns
    }

    #[inline(always)]
    pub fn is_true(&self, index: u8) -> bool {
        self.truths.get() >> index & 1 != 0
    }

    #[inline(always)]
    pub fn value(&self, index: u8, column: Column) -> Value<'gc> {
        match column {
            Column::Condition => self.is_true(index).into(),
            Column::Value(position) => self.values[position as usize].get(),
        }
    }

    pub fn set(
        this: Gc<'gc, Self>,
        index: u8,
        column: Column,
        value: Value<'gc>,
        mc: &Mutation<'gc>,
    ) {
        match column {
            Column::Condition => {
                let others = this.truths.get() & !(1 << index);
                this.truths
                    .set(others | Columns::from(value.coerce_to_boolean()) << index);
            }
            Column::Value(position) => {
                let values = field!(Gc::write(mc, this), Row, values);
                values[position as usize].unlock().set(value);
            }
        }
        this.known.set(this.known.get() | 1 << index);
    }

    /// Something has changed that these columns rely on.
    pub fn forget(&self, columns: Columns) {
        self.known.set(self.known.get() & !columns);
    }

    fn drop(this: Gc<'gc, Self>, mc: &Mutation<'gc>) {
        let row = Gc::write(mc, this);
        unlock!(row, Row, element).set(None);
        let values = field!(row, Row, values);
        for position in 0..MAX_VALUES {
            values[position].unlock().set(Value::Undefined);
        }
        this.known.set(0);
    }
}

/// The rows for the elements that a loop has come across.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Table<'gc> {
    /// The rows in the order of the list. As lists change, they can also belong somewhere else.
    order: RefLock<Vec<Gc<'gc, Row<'gc>>>>,

    by_element: RefLock<FnvHashMap<ValueKey<'gc>, Gc<'gc, Row<'gc>>>>,

    /// The last period in which it was of use, see `Memos::period`.
    last_use: Cell<u32>,

    /// Set if it turned out not to know about all changes.
    is_wrong: Cell<bool>,
}

impl<'gc> Table<'gc> {
    pub fn new(mc: &Mutation<'gc>) -> Gc<'gc, Self> {
        let table = Self {
            order: Default::default(),
            by_element: Default::default(),
            last_use: Cell::new(0),
            is_wrong: Cell::new(false),
        };
        Gc::new(mc, table)
    }

    pub fn is_wrong(&self) -> bool {
        self.is_wrong.get()
    }

    pub fn give_up(this: Gc<'gc, Self>, mc: &Mutation<'gc>) {
        this.is_wrong.set(true);
        Self::drop_rows(this, mc);
    }

    /// Takes note of being used. Returns whether that's for the first time in a while.
    pub fn note_use(&self, period: u32) -> bool {
        let is_empty = self.last_use.replace(period) == 0;
        is_empty
    }

    #[inline(always)]
    pub fn row(
        this: Gc<'gc, Self>,
        position: usize,
        element: Object<'gc>,
        mc: &Mutation<'gc>,
    ) -> Gc<'gc, Row<'gc>> {
        if let Some(row) = this.order.borrow().get(position)
            && row.is_for(element)
        {
            return *row;
        }
        Self::find_row(this, position, element, mc)
    }

    #[inline(never)]
    fn find_row(
        this: Gc<'gc, Self>,
        position: usize,
        element: Object<'gc>,
        mc: &Mutation<'gc>,
    ) -> Gc<'gc, Row<'gc>> {
        // Most of these could be of elements that aren't in the list any more
        let count = this.by_element.borrow().len();
        if count > MAX_ROWS || count > this.order.borrow().len() * 2 + 64 {
            Self::drop_rows(this, mc);
        }

        let table = Gc::write(mc, this);
        let mut by_element = unlock!(table, Table, by_element).borrow_mut();
        let row = *(by_element.entry(ValueKey(element.into())))
            .or_insert_with(|| Gc::new(mc, Row::new(element)));

        let mut order = unlock!(table, Table, order).borrow_mut();
        if position >= order.len() {
            order.resize(position + 1, row);
        }
        order[position] = row;
        row
    }

    fn drop_rows(this: Gc<'gc, Self>, mc: &Mutation<'gc>) {
        let table = Gc::write(mc, this);
        unlock!(table, Table, order).borrow_mut().clear();
        for (_, row) in unlock!(table, Table, by_element).borrow_mut().drain() {
            Row::drop(row, mc);
        }
    }

    /// Drops everything if it hasn't been used since the given period. Returns whether there's
    /// still something left.
    pub fn drop_unused(this: Gc<'gc, Self>, since: u32, mc: &Mutation<'gc>) -> bool {
        let is_used = this.last_use.get() >= since;
        if !is_used {
            this.last_use.set(0);
            Self::drop_rows(this, mc);
        }
        is_used
    }
}
