//! Working out what parts of methods come to, without running their instructions
//!
//! Games call small functions that only read something hundreds of thousands of times per second.
//! And they have loops that go through long lists to find the few elements that they do something
//! with. All of that takes many instructions, in particular if somebody has obfuscated them.
//!
//! A [`Formula`] says what such a part of a method comes to. It consists of expressions that only
//! read things, and of steps that find out which of these are needed, depending on conditions. When
//! a part turns out to be used a lot, `formula::translation` makes a formula from its instructions.
//! That leaves out everything that isn't relevant to the result, nothing has to be worked out
//! twice, and there's neither an operand stack nor an activation.
//!
//! What a loop needs to know about the elements of a list is also kept, see `formula::table`, and
//! so is what some methods return, see `formula::results`.
//!
//! Scripts can't notice any of this, other than by how long things take. Formulas have no effect on
//! anything, and whenever they come across something that they don't cover, such as an error, that
//! part of the method is simply run as usual. Every now and then, that's also done in spite of there
//! being a result, to check that it's right.

mod expression;
pub mod results;
pub mod table;
mod translation;

use crate::avm2::activation::Activation;
use crate::avm2::function::{FunctionArgs, display_function, exec};
use crate::avm2::memo::{Readers, is_same};
use crate::avm2::method::Method;
use crate::avm2::object::{Object, TObject};
use crate::avm2::scope::ScopeChain;
use crate::avm2::stack::StackFrame;
use crate::avm2::value::Value;
use crate::avm2::vtable::ClassBoundMethod;
use crate::string::WString;

use expression::{
    Binary, Expression, Id, Ids, Inputs, Reads, bit, coerced, equals, ids_in, with_operands,
};
use gc_arena::barrier::{Write, field, unlock};
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc};
use results::{Found, OwnResults};
use smallvec::{SmallVec, smallvec};
use std::cell::Cell;
use std::fmt;
use table::{Column, Columns, Row, Table};
use translation::{translate_loop, translate_method};

/// After how many attempts to look at how often a formula has been of use.
const ATTEMPTS_PER_REVIEW: u16 = 256;

/// How many times to do without a formula if it turned out to be of no use. That's eight times as
/// often after each time that this happens.
const FIRST_PAUSE: u32 = 128;

/// How many times to look for a formula of the same loop, with another element as the example.
const MAX_TRANSLATIONS: u32 = 8;

/// How much more often than a formula of a method to check what a table says about an element.
const LIST_CHECKS: u32 = 16;

/// How many times a method has to be called for the same object before it's worth it to keep what it
/// returns.
const MIN_REPETITIONS: u32 = 8;

/// How many expressions it takes for that to be worth it.
const MIN_EXPRESSIONS: u32 = 6;

/// The most ways through the steps to remember while a loop goes through a list.
const MAX_TRACES: usize = 6;

type StepId = u16;

/// The first step of each formula. It stands for everything that isn't covered.
const UNKNOWN: StepId = 0;

/// Stands for something that isn't in a column.
const NO_COLUMN: u8 = u8::MAX;

/// A step on the way to the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Collect)]
#[collect(require_static)]
struct Step {
    /// The expressions that have to be worked out first.
    needs: Ids,

    /// These are the ones if there's a row for the element, along with the columns that have to be
    /// known.
    needs_beside_row: Ids,
    columns: Columns,

    /// The column that the condition is in.
    condition_column: u8,

    next: Next,
}

/// Why a row couldn't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    /// The formula doesn't cover this.
    Unknown,

    /// Nobody would get to know if something changes that it relies on.
    NotKept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// Goes on with one of these steps.
    Test {
        condition: Id,
        if_true: StepId,
        if_false: StepId,
    },

    /// This is what the method returns.
    Return(Id),

    /// The loop does nothing with the element, except for changing registers as described by one of
    /// the `Formula::outcomes`.
    Skip(u16),

    /// The formula doesn't cover this.
    Unknown,
}

/// An expression that only depends on the element, and that rows have a column for.
#[derive(Clone, Copy, Debug, Collect)]
#[collect(require_static)]
struct ColumnSource {
    id: Id,
    column: Column,

    /// Everything that has to be worked out for that.
    needs: Ids,
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct Formula<'gc> {
    expressions: Box<[Expression<'gc>]>,
    steps: Box<[Step]>,
    start: StepId,

    /// What a loop leaves in its registers, for each way to go through the body.
    outcomes: Box<[Box<[(u32, Id)]>]>,

    /// The expressions that stay the same for all elements of a list.
    #[collect(require_static)]
    context: Ids,

    columns: Box<[ColumnSource]>,

    /// The column that each of the expressions has.
    column_of: Box<[u8]>,

    /// Whether it takes a while to work this out, so that objects should remember the result.
    is_worth_keeping: bool,
}

impl fmt::Debug for Formula<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Formula")
            .field("expressions", &self.expressions.len())
            .field("steps", &self.steps.len())
            .field("outcomes", &self.outcomes.len())
            .field("columns", &self.columns.len())
            .finish()
    }
}

/// How many of the elements a loop has nothing to do with, and what they leave in its registers.
type Skipped<'gc> = (usize, Vec<(u32, Value<'gc>)>);

/// The way that a loop has taken through the steps for one of the elements. It's likely that the
/// next one goes the same way, and then most of the conditions don't have to be looked at again.
#[derive(Default)]
struct Trace<'gc> {
    /// The columns that this way depends on, and which of them were `true`.
    columns: Columns,
    truths: Columns,

    /// All expressions that are the same for elements with that in these columns.
    fixed: Ids,

    /// The columns that have to be equal to something that's the same for all elements, or that must
    /// not be, before anything else gets worked out.
    comparisons: SmallVec<[Comparison<'gc>; 4]>,

    /// The expressions that aren't needed because of that.
    compared: Ids,

    /// What else has to be worked out, in order.
    order: SmallVec<[Id; 32]>,

    /// The conditions that depend on this.
    tests: SmallVec<[TracedTest; 8]>,

    /// What it came to.
    outcome: u16,
}

/// Compares what's in a column.
struct Comparison<'gc> {
    index: u8,
    column: Column,
    value: Value<'gc>,
    is_equal: bool,

    /// Whether it's the kind of equality that doesn't convert anything.
    is_strict: bool,
}

struct TracedTest {
    condition: Id,
    is_true: bool,

    /// How much of `Trace::order` comes before it.
    end: usize,
}

impl<'gc> Formula<'gc> {
    /// Goes through the steps until there's a result. Returns `None` if something couldn't be
    /// worked out. The values of the expressions given by `known` must be in `values` already, and
    /// that's not necessarily right any more then.
    #[inline]
    fn follow_steps(
        &self,
        inputs: &Inputs<'_, 'gc>,
        values: &StackFrame<'_, 'gc>,
        known: &mut Ids,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Next> {
        let mut id = self.start;
        loop {
            let step = &self.steps[id as usize];
            self.work_out(step.needs, inputs, values, known, activation)?;

            let Next::Test {
                condition,
                if_true,
                if_false,
            } = step.next
            else {
                return Some(step.next);
            };
            let is_true = values.value_at(condition.into()).coerce_to_boolean();
            id = if is_true { if_true } else { if_false };
        }
    }

    #[inline(always)]
    fn work_out(
        &self,
        ids: Ids,
        inputs: &Inputs<'_, 'gc>,
        values: &StackFrame<'_, 'gc>,
        known: &mut Ids,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<()> {
        for id in ids_in(ids & !*known) {
            let value_of = |id: Id| values.value_at(id.into());
            let put = |value| values.set_value_at(id.into(), value);
            self.expressions[id as usize].work_out(value_of, inputs, activation, put)?;
        }
        *known |= ids;
        Some(())
    }

    /// Like `follow_steps`, but with the help of what's known about the element. Also returns the
    /// way that this has taken.
    #[inline(never)]
    fn follow_steps_with_row(
        &self,
        row: Gc<'gc, Row<'gc>>,
        inputs: &Inputs<'_, 'gc>,
        values: &StackFrame<'_, 'gc>,
        known: &mut Ids,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Trace<'gc>, Failure> {
        let mut trace = Trace {
            fixed: self.context,
            ..Default::default()
        };
        let mut step_id = self.start;
        loop {
            let step = &self.steps[step_id as usize];
            let missing = step.columns & !row.known();
            if missing != 0 {
                self.fill_in(missing, row, inputs, values, activation)?;
            }
            trace.columns |= step.columns;

            for id in ids_in(step.needs_beside_row & !*known) {
                (self.work_out_with_row(id, &row, inputs, values, activation))
                    .ok_or(Failure::Unknown)?;
                *known |= bit(id);

                let is_fixed = match self.column_of[id as usize] {
                    NO_COLUMN => {
                        let operands = self.expressions[id as usize].operands();
                        operands != 0 && operands & !trace.fixed == 0
                    }
                    index => self.columns[index as usize].column == Column::Condition,
                };
                if is_fixed {
                    trace.fixed |= bit(id);
                }
                if self.context & bit(id) == 0 {
                    trace.order.push(id);
                }
            }

            match step.next {
                Next::Test {
                    condition,
                    if_true,
                    if_false,
                } => {
                    let is_true = match step.condition_column {
                        NO_COLUMN => values.value_at(condition.into()).coerce_to_boolean(),
                        index => row.is_true(index),
                    };
                    if step.condition_column == NO_COLUMN && trace.fixed & bit(condition) == 0 {
                        trace.tests.push(TracedTest {
                            condition,
                            is_true,
                            end: trace.order.len(),
                        });
                        self.simplify_test(&mut trace, values);
                    }
                    step_id = if is_true { if_true } else { if_false };
                }
                Next::Skip(outcome) => {
                    trace.outcome = outcome;
                    trace.truths = row.truths(trace.columns);
                    self.simplify_order(&mut trace);
                    return Ok(trace);
                }
                _ => return Err(Failure::Unknown),
            }
        }
    }

    /// Turns the last test of a trace into a comparison, if all it does is to compare a column with
    /// something that's the same for all elements.
    fn simplify_test(&self, trace: &mut Trace<'gc>, values: &StackFrame<'_, 'gc>) {
        let Some(test) = trace.tests.last() else {
            return;
        };
        let condition = test.condition;
        let is_equal = test.is_true;
        let Expression::Binary(operation @ (Binary::Equals | Binary::StrictEquals), a, b) =
            self.expressions[condition as usize]
        else {
            return;
        };

        for (a, b) in [(a, b), (b, a)] {
            let index = self.column_of[a as usize];
            if index != NO_COLUMN && trace.fixed & bit(b) != 0 {
                trace.comparisons.push(Comparison {
                    index,
                    column: self.columns[index as usize].column,
                    value: values.value_at(b.into()),
                    is_equal,
                    is_strict: operation == Binary::StrictEquals,
                });
                trace.compared |= bit(condition);
                trace.tests.pop();
                return;
            }
        }
    }

    /// Leaves out what a trace doesn't need, now that everything that depends on it is known.
    fn simplify_order(&self, trace: &mut Trace<'gc>) {
        let mut needs = trace
            .tests
            .iter()
            .fold(0, |ids, test| ids | bit(test.condition));
        for id in trace.order.iter().rev() {
            if needs & bit(*id) != 0 && self.column_of[*id as usize] == NO_COLUMN {
                needs |= self.expressions[*id as usize].operands();
            }
        }

        // Whatever could fail has to be worked out in any case
        let can_fail = |id: Id| {
            self.column_of[id as usize] == NO_COLUMN
                && trace.compared & bit(id) == 0
                && !matches!(self.expressions[id as usize], Expression::Element)
        };
        let is_needed = |id: Id| needs & bit(id) != 0 || can_fail(id);
        for test in &mut trace.tests {
            let before = &trace.order[..test.end];
            test.end = before.iter().filter(|id| is_needed(**id)).count();
        }
        trace.order.retain(|id| is_needed(*id));
    }

    /// Whether another element goes the same way.
    #[inline(always)]
    fn follow_trace(
        &self,
        trace: &Trace<'gc>,
        row: &Row<'gc>,
        inputs: &Inputs<'_, 'gc>,
        values: &StackFrame<'_, 'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> bool {
        if trace.columns & !row.known() != 0 || row.truths(trace.columns) != trace.truths {
            return false;
        }
        let is_as_expected = |comparison: &Comparison<'gc>| {
            let value = row.value(comparison.index, comparison.column);
            let is_equal = if comparison.is_strict {
                Some(value.strict_eq(&comparison.value))
            } else {
                equals(value, comparison.value)
            };
            is_equal == Some(comparison.is_equal)
        };
        if !trace.comparisons.iter().all(is_as_expected) {
            return false;
        }

        let mut start = 0;
        let ends = trace.tests.iter().map(|test| test.end);
        for (i, end) in ends.chain([trace.order.len()]).enumerate() {
            for id in &trace.order[start..end] {
                if (self.work_out_with_row(*id, row, inputs, values, activation)).is_none() {
                    return false;
                }
            }
            start = end;

            if let Some(test) = trace.tests.get(i) {
                let condition = values.value_at(test.condition.into());
                if condition.coerce_to_boolean() != test.is_true {
                    return false;
                }
            }
        }
        true
    }

    /// Works out an expression, or takes it from the row.
    #[inline(always)]
    fn work_out_with_row(
        &self,
        id: Id,
        row: &Row<'gc>,
        inputs: &Inputs<'_, 'gc>,
        values: &StackFrame<'_, 'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<()> {
        let put = |value| values.set_value_at(id.into(), value);
        match self.column_of[id as usize] {
            NO_COLUMN => {
                let value_of = |id: Id| values.value_at(id.into());
                self.expressions[id as usize].work_out(value_of, inputs, activation, put)
            }
            index => {
                put(row.value(index, self.columns[index as usize].column));
                Some(())
            }
        }
    }

    /// Works out columns of a row. They are kept until something changes that they rely on.
    #[inline(never)]
    fn fill_in(
        &self,
        columns: Columns,
        row: Gc<'gc, Row<'gc>>,
        inputs: &Inputs<'_, 'gc>,
        values: &StackFrame<'_, 'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Failure> {
        let mc = activation.gc();
        for index in ids_in(columns.into()).map(|index| index as u8) {
            let source = &self.columns[index as usize];

            // Everything has to be read again to know where it is
            let reads = Reads::new();
            let inputs = Inputs {
                reads: Some(&reads),
                ..*inputs
            };
            self.work_out(source.needs, &inputs, values, &mut 0, activation)
                .ok_or(Failure::Unknown)?;

            let is_kept = reads
                .into_parts()
                .is_some_and(|parts| Readers::let_row_know(&parts, row, 1 << index, mc));
            if !is_kept {
                return Err(Failure::NotKept);
            }
            let value = values.value_at(source.id.into());
            Row::set(row, index, source.column, value, mc);
        }
        Ok(())
    }

    /// Returns what the method would, given its receiver and arguments. `None` means that it has to
    /// be run to find out.
    #[inline]
    fn result(
        this: Gc<'gc, Self>,
        registers: &[Cell<Value<'gc>>],
        scope: ScopeChain<'gc>,
        reads: Option<&Reads<'gc>>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        match registers {
            // Everything has to be read again if somebody wants to know where it is
            [receiver] if this.is_worth_keeping && reads.is_none() => {
                Self::own_result(this, receiver, scope, activation)
            }
            _ => this.work_out_result(registers, scope, reads, activation),
        }
    }

    /// Returns the result for this object if that's still known, and keeps it if that's worth it.
    fn own_result(
        this: Gc<'gc, Self>,
        receiver: &Cell<Value<'gc>>,
        scope: ScopeChain<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        let registers = std::slice::from_ref(receiver);
        let Value::Object(object) = receiver.get() else {
            return this.work_out_result(registers, scope, None, activation);
        };

        let mc = activation.gc();
        let index = match OwnResults::find(object, this) {
            Found::Value(value) => return Some(value),
            Found::Place(index) => index,
            Found::Useless => return this.work_out_result(registers, scope, None, activation),
            Found::Nothing => {
                let memos = &mut activation.context.avm2.memos;
                let least = MIN_REPETITIONS.min(memos.settings.min_calls);
                let method = Gc::as_ptr(this).cast();
                if !(memos.candidates).note_call(object.as_ptr().cast(), method, least) {
                    return this.work_out_result(registers, scope, None, activation);
                }
                OwnResults::add(object, this, mc)
            }
        };

        let reads = Reads::new();
        let value = this.work_out_result(registers, scope, Some(&reads), activation)?;
        let is_kept = reads.into_parts().is_some_and(|parts| {
            let results = Readers::own_results_or_new(object, mc);
            Readers::let_results_know(&parts, results, 1 << index, mc)
        });
        OwnResults::keep(object, index, is_kept.then_some(value), mc);
        Some(value)
    }

    fn work_out_result(
        &self,
        registers: &[Cell<Value<'gc>>],
        scope: ScopeChain<'gc>,
        reads: Option<&Reads<'gc>>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        let inputs = Inputs {
            registers,
            element: Value::Undefined,
            scope,
            reads,
        };

        let stack = activation.context.avm2.stack;
        let values = stack.get_used_frame(self.expressions.len());
        let result = match self.follow_steps(&inputs, &values, &mut 0, activation) {
            Some(Next::Return(id)) => Some(values.value_at(id.into())),
            _ => None,
        };
        stack.dispose_stack_frame(values);
        result
    }

    /// The slot of the receiver that a method returns, if it does nothing else.
    fn own_slot(&self) -> Option<u32> {
        let step = &self.steps[self.start as usize];
        let Next::Return(result) = step.next else {
            return None;
        };
        let Expression::Slot { object, slot } = self.expressions[result as usize] else {
            return None;
        };
        let is_receiver = matches!(self.expressions[object as usize], Expression::Register(0));
        (is_receiver && step.needs == bit(result) | bit(object)).then_some(slot)
    }

    /// Finds out how many of the elements a loop does nothing with, beginning with the first one.
    /// The table is for the whole list, which has `start` other elements before these.
    fn skip(
        &self,
        elements: impl Iterator<Item = Value<'gc>> + Clone,
        start: usize,
        mut table: Option<Gc<'gc, Table<'gc>>>,
        registers: &[Cell<Value<'gc>>],
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Skipped<'gc>> {
        let mut inputs = Inputs {
            registers,
            element: Value::Undefined,
            scope: activation.outer_scope(),
            reads: None,
        };

        let stack = activation.context.avm2.stack;
        let values = stack.get_used_frame(self.expressions.len());
        let mut known = 0;
        let mut traces: SmallVec<[Trace<'gc>; 2]> = SmallVec::new();

        // One of the elements isn't looked up, to see whether the table is right about it
        let mut unchecked = match table {
            Some(_) => activation.element_to_check(elements.clone().count()),
            None => None,
        };

        // How many elements there were up to the last one that went this way
        let mut last: SmallVec<[usize; 16]> = smallvec![0; self.outcomes.len()];
        let mut count = 0;
        for element in elements.clone() {
            inputs.element = element;
            known &= self.context;

            let mut outcome = Err(Failure::NotKept);
            if let (Some(table), Value::Object(element)) = (table, element) {
                let row = Table::row(table, start + count, element, activation.gc());
                let found = (traces.iter())
                    .find(|trace| self.follow_trace(trace, &row, &inputs, &values, activation));
                outcome = match found {
                    Some(trace) => Ok(trace.outcome),
                    None => {
                        let known = &mut known;
                        let trace =
                            self.follow_steps_with_row(row, &inputs, &values, known, activation);
                        trace.map(|trace| {
                            let outcome = trace.outcome;
                            if traces.len() < MAX_TRACES {
                                traces.push(trace);
                            }
                            outcome
                        })
                    }
                };
                if let Err(Failure::NotKept) = outcome {
                    Table::give_up(table, activation.gc());
                }
            }
            if let Err(Failure::NotKept) = outcome {
                table = table.filter(|table| !table.is_wrong());
                known = 0;
                outcome = match self.follow_steps(&inputs, &values, &mut known, activation) {
                    Some(Next::Skip(outcome)) => Ok(outcome),
                    _ => Err(Failure::Unknown),
                };
            }
            let Ok(outcome) = outcome else {
                break;
            };
            if unchecked == Some(count) {
                unchecked = None;
                let context = &mut (known & self.context);
                let expected = self.follow_steps(&inputs, &values, context, activation);
                if !activation.is_right(table, expected == Some(Next::Skip(outcome))) {
                    break;
                }
            }
            count += 1;
            last[outcome as usize] = count;
        }

        let left = self.registers_after(&last, elements, &mut inputs, &values, activation);
        stack.dispose_stack_frame(values);
        Some((count, left?)).filter(|(count, _)| *count > 0)
    }

    /// Works out what the elements have left in the registers. Each of these gets its value from
    /// the last element that has set it.
    fn registers_after(
        &self,
        last: &[usize],
        elements: impl Iterator<Item = Value<'gc>> + Clone,
        inputs: &mut Inputs<'_, 'gc>,
        values: &StackFrame<'_, 'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Vec<(u32, Value<'gc>)>> {
        let mut order: SmallVec<[usize; 16]> = (0..last.len()).filter(|i| last[*i] > 0).collect();
        order.sort_unstable_by_key(|i| std::cmp::Reverse(last[*i]));

        let mut left: Vec<(u32, Value<'gc>)> = Vec::new();
        for outcome in order {
            inputs.element = elements.clone().nth(last[outcome] - 1)?;
            let mut known = 0;
            for (register, id) in &self.outcomes[outcome] {
                if left.iter().any(|(r, _)| r == register) {
                    continue;
                }
                let needs = with_operands(&self.expressions, bit(*id));
                self.work_out(needs, inputs, values, &mut known, activation)?;
                left.push((*register, values.value_at((*id).into())));
            }
        }
        Some(left)
    }
}

/// Whether there's a formula for something, or whether it's worth it to look for one.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Finding<'gc> {
    formula: Lock<Option<Gc<'gc, Formula<'gc>>>>,

    /// How many more times to do without a formula. That's always the case for `u32::MAX`.
    pause: Cell<u32>,

    /// How often in a row it was of no use to have a formula, or to look for one.
    failures: Cell<u8>,

    /// Set until this has been asked for once.
    is_new: Cell<bool>,

    /// How often the formula has been tried since the last review, and has been of use.
    attempts: Cell<u16>,
    successes: Cell<u16>,

    /// The slot of the receiver that a getter returns, if it does nothing else. Otherwise, it's
    /// `u32::MAX`.
    slot: Cell<u32>,
}

impl<'gc> Finding<'gc> {
    pub fn new() -> Self {
        Self {
            formula: Lock::new(None),
            pause: Cell::new(0),
            failures: Cell::new(0),
            is_new: Cell::new(true),
            attempts: Cell::new(0),
            successes: Cell::new(0),
            slot: Cell::new(u32::MAX),
        }
    }

    /// Whether this is the time to use a formula, or to look for one. That has to be asked each time
    /// that it could be done.
    #[inline(always)]
    pub fn is_due(&self) -> bool {
        match self.pause.get() {
            0 => true,
            u32::MAX => false,
            pause => {
                self.pause.set(pause - 1);
                false
            }
        }
    }

    pub fn formula(&self) -> Option<Gc<'gc, Formula<'gc>>> {
        self.formula.get()
    }

    /// Returns the value of a slot of the receiver, if that's all that the method does.
    #[inline(always)]
    pub fn own_slot(&self, receiver: Value<'gc>) -> Option<Value<'gc>> {
        match (self.slot.get(), receiver) {
            (u32::MAX, _) => None,
            (slot, Value::Object(receiver)) => Some(receiver.get_slot(slot as usize)),
            _ => None,
        }
    }

    fn give_up(&self) {
        self.pause.set(u32::MAX);
        self.slot.set(u32::MAX);
    }

    /// Does without a formula for some time, which gets longer each time that this happens.
    fn put_off(&self) {
        let failures = self.failures.get().saturating_add(1);
        self.failures.set(failures);
        self.pause.set(FIRST_PAUSE << (3 * failures.min(7)));
    }

    pub fn set_formula(this: &Write<Self>, formula: Gc<'gc, Formula<'gc>>) {
        unlock!(this, Finding, formula).set(Some(formula));
        this.slot.set(formula.own_slot().unwrap_or(u32::MAX));
        this.pause.set(0);
        this.failures.set(0);
    }

    /// Takes note of an attempt to use the formula. If that's rarely successful, it isn't used for a
    /// while.
    fn note_attempt(&self, is_success: bool) {
        self.successes.set(self.successes.get() + is_success as u16);
        self.attempts.set(self.attempts.get() + 1);
        if self.attempts.get() >= ATTEMPTS_PER_REVIEW {
            self.attempts.set(0);
            if self.successes.replace(0) >= ATTEMPTS_PER_REVIEW / 4 {
                self.failures.set(0);
            } else {
                self.put_off();
            }
        }
    }
}

/// A loop over the elements of a list that might do nothing with most of them.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Loop<'gc> {
    pub object_register: u32,
    pub index_register: u32,

    /// Where the instruction is that goes on to the next element.
    header: usize,

    /// Where the instructions are that get executed for each element.
    body: usize,

    finding: Finding<'gc>,

    /// How many elements there have been before the first formula, and how often one has been looked
    /// for.
    elements: Cell<u32>,
    translations: Cell<u32>,

    /// What's known about the elements, once that seems worth it.
    table: Lock<Option<Gc<'gc, Table<'gc>>>>,

    /// How many elements have been skipped so far.
    skipped: Cell<usize>,
}

impl fmt::Debug for Loop<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Loop")
            .field("object_register", &self.object_register)
            .field("index_register", &self.index_register)
            .field("header", &self.header)
            .field("body", &self.body)
            .finish()
    }
}

impl<'gc> Loop<'gc> {
    pub fn new(object_register: u32, index_register: u32, header: usize, body: usize) -> Self {
        Self {
            object_register,
            index_register,
            header,
            body,
            finding: Finding::new(),
            elements: Cell::new(0),
            translations: Cell::new(0),
            table: Lock::new(None),
            skipped: Cell::new(0),
        }
    }

    /// See `Finding::is_due`.
    #[inline(always)]
    pub fn is_due(&self) -> bool {
        self.finding.is_due()
    }
}

impl<'gc> Activation<'_, 'gc> {
    /// Moves on past the elements of a list that a loop does nothing with. This leaves the
    /// registers as if the loop had gone through each of them.
    #[inline(never)]
    pub fn skip_by_formula(&mut self, method: Method<'gc>, this: Gc<'gc, Loop<'gc>>) {
        let list = self.local_register(this.object_register);
        let index = self.local_register(this.index_register);
        let (Value::Object(list), Value::Integer(index)) = (list, index) else {
            return;
        };
        let Ok(start) = usize::try_from(index) else {
            return;
        };

        let skipped = match list {
            Object::VectorObject(vector) => {
                let elements = vector.storage();
                let elements = elements.storage();
                let left = elements.get(start..).unwrap_or_default().iter().copied();
                self.count_skipped(method, this, left, start, elements.len())
            }
            Object::ArrayObject(array) => {
                let elements = array.storage();
                let elements = elements.as_dense().unwrap_or_default();
                let left = elements.get(start..).unwrap_or_default().iter();
                let left = left.map_while(|element| *element);
                self.count_skipped(method, this, left, start, elements.len())
            }
            _ => None,
        };

        if let Some((count, registers)) = skipped {
            for (register, value) in registers {
                self.set_local_register(register, value);
            }
            self.set_local_register(this.index_register, (start + count) as u32);
        }
    }

    /// The elements are those that are left of a list that has `length` elements altogether.
    fn count_skipped(
        &mut self,
        method: Method<'gc>,
        this: Gc<'gc, Loop<'gc>>,
        elements: impl Iterator<Item = Value<'gc>> + Clone,
        start: usize,
        length: usize,
    ) -> Option<Skipped<'gc>> {
        let first = elements.clone().next()?;
        let finding = &this.finding;
        let formula = match finding.formula() {
            Some(formula) => formula,
            None => {
                let settings = self.context.avm2.memos.settings;
                this.elements.set(this.elements.get().saturating_add(1));
                if this.elements.get() < settings.min_elements || !settings.is_enabled {
                    return None;
                }
                self.find_formula(method, this, first)?
            }
        };

        let table = self.table_for(this, &formula, length);
        let registers = self.registers(method);
        let skipped = formula.skip(elements, start, table, registers, self);
        finding.note_attempt(skipped.is_some());
        if let Some((count, _)) = &skipped {
            this.skipped.set(this.skipped.get().saturating_add(*count));
        } else if !finding.is_due() && this.translations.get() < MAX_TRANSLATIONS {
            // It could do nothing with other elements than with the one that was the example
            let failures = finding.failures.get();
            self.find_formula(method, this, first);
            finding.failures.set(failures);
            finding.put_off();
        }
        skipped
    }

    fn find_formula(
        &mut self,
        method: Method<'gc>,
        this: Gc<'gc, Loop<'gc>>,
        example: Value<'gc>,
    ) -> Option<Gc<'gc, Formula<'gc>>> {
        let mc = self.gc();
        this.finding.put_off();
        this.translations.set(this.translations.get() + 1);

        let formula = translate_loop(self, method, &this, example);
        tracing::debug!("{} at {}: {formula:?}", name_of(method), this.header);
        let formula = Gc::new(mc, formula?);
        Finding::set_formula(field!(Gc::write(mc, this), Loop, finding), formula);

        // The columns are other ones now
        unlock!(Gc::write(mc, this), Loop, table).set(None);
        Some(formula)
    }

    /// Returns the table to be used for a list with the given number of elements, if there's one.
    fn table_for(
        &mut self,
        this: Gc<'gc, Loop<'gc>>,
        formula: &Formula<'gc>,
        length: usize,
    ) -> Option<Gc<'gc, Table<'gc>>> {
        let settings = &self.context.avm2.memos.settings;
        if formula.columns.is_empty() || length < settings.min_length as usize {
            return None;
        }

        let least = length.saturating_mul(settings.min_passes as usize);
        let mc = self.gc();
        let table = match this.table.get() {
            Some(table) if table.is_wrong() => return None,
            Some(table) => table,
            None if this.skipped.get() >= least => {
                let table = Table::new(mc);
                unlock!(Gc::write(mc, this), Loop, table).set(Some(table));
                table
            }
            None => return None,
        };
        self.context.avm2.memos.note_table_use(table);
        Some(table)
    }

    /// Every now and then, returns the position of an element that should be checked.
    fn element_to_check(&mut self, length: usize) -> Option<usize> {
        let memos = &mut self.context.avm2.memos;
        memos.unchecked_lists += 1;
        if memos.unchecked_lists.saturating_mul(LIST_CHECKS) < memos.settings.check_interval {
            return None;
        }
        memos.unchecked_lists = 0;
        memos.statistics.checks += 1;
        // It should be another one each time
        (memos.statistics.checks as usize).checked_rem(length)
    }

    /// Takes note of what has come out of a check. A table that was wrong isn't used any more.
    fn is_right(&mut self, table: Option<Gc<'gc, Table<'gc>>>, is_right: bool) -> bool {
        if !is_right {
            self.context.avm2.memos.statistics.mistakes += 1;
            tracing::error!("A table was wrong about an element");
            if let Some(table) = table {
                Table::give_up(table, self.gc());
            }
        }
        is_right
    }

    /// Works out what a method returns, if there's a formula for that. This has to be asked for
    /// each time that it's called, so that there's one as soon as that seems worth it.
    #[inline(never)]
    pub fn work_out(
        &mut self,
        bound_method: &ClassBoundMethod<'gc>,
        receiver: Value<'gc>,
        arguments: FunctionArgs<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        let method = bound_method.method;
        let finding = method.finding();
        if finding.formula().is_none() {
            let settings = self.context.avm2.memos.settings;
            if !settings.is_enabled || !method.has_body() {
                finding.give_up();
                return None;
            }
            if finding.is_new.replace(false) || !method.is_verified() {
                finding.pause.set(settings.min_calls - 1);
                return None;
            }
        }

        // Missing arguments are rare for functions that get called a lot
        let signature = method.resolved_param_config();
        if signature.len() != arguments.len() {
            return None;
        }
        let mut registers: SmallVec<[Cell<Value<'gc>>; 6]> = SmallVec::new();
        registers.push(Cell::new(receiver));
        for (argument, parameter) in arguments.iter().zip(signature) {
            registers.push(Cell::new(match parameter.param_type {
                Some(class) => coerced(argument, class)?,
                None => argument,
            }));
        }

        let formula = formula_of(self, bound_method, &registers)?;
        let result = Formula::result(formula, &registers, bound_method.scope(), None, self);
        finding.note_attempt(result.is_some());

        let memos = &mut self.context.avm2.memos;
        memos.unchecked_formulas += 1;
        if memos.unchecked_formulas >= memos.settings.check_interval {
            memos.unchecked_formulas = 0;
            return self.check_formula(bound_method, receiver, arguments, result?);
        }
        result
    }

    /// Runs a method in spite of there being a result for it, to see whether that's right. Returns
    /// `None` if it isn't.
    #[cold]
    fn check_formula(
        &mut self,
        bound_method: &ClassBoundMethod<'gc>,
        receiver: Value<'gc>,
        arguments: FunctionArgs<'_, 'gc>,
        result: Value<'gc>,
    ) -> Option<Value<'gc>> {
        let method = bound_method.method;
        let scope = bound_method.scope();
        let superclass = bound_method.super_class_obj;
        let expected = exec(method, scope, receiver, superclass, arguments, self, None);
        let statistics = &mut self.context.avm2.memos.statistics;
        statistics.checks += 1;
        let is_nan = |value: Value<'gc>| matches!(value, Value::Number(n) if n.is_nan());
        if let Ok(value) = &expected
            && (is_same(*value, result) || (is_nan(*value) && is_nan(result)))
        {
            return Some(result);
        }

        statistics.mistakes += 1;
        let name = name_of(method);
        tracing::error!("Worked out {result:?} for {name}, but it should be {expected:?}");
        method.finding().give_up();
        None
    }
}

fn name_of(method: Method<'_>) -> WString {
    let mut name = WString::new();
    display_function(&mut name, method);
    name
}

/// Returns the formula of a method, and looks for one if that hasn't been done yet. The given values
/// are an example of what it could be called with.
fn formula_of<'gc>(
    activation: &mut Activation<'_, 'gc>,
    bound_method: &ClassBoundMethod<'gc>,
    registers: &[Cell<Value<'gc>>],
) -> Option<Gc<'gc, Formula<'gc>>> {
    let method = bound_method.method;
    let finding = method.finding();
    if let Some(formula) = finding.formula() {
        return Some(formula);
    }
    let has_failed = finding.pause.get() > 0 && finding.failures.get() > 0;
    if has_failed || !method.is_verified() {
        return None;
    }

    // It could call itself
    finding.put_off();
    let formula = translate_method(activation, method, bound_method.scope(), registers);
    tracing::debug!("{}: {formula:?}", name_of(method));
    let formula = Gc::new(activation.gc(), formula?);
    method.set_formula(formula, activation.gc());
    Some(formula)
}
