//! Making formulas from instructions, see `avm2::formula`
//!
//! This goes through all of the ways that a method, or the body of a loop, could take. Instead of
//! working out any values, it takes note of the expressions that they come from. Ways that lead to
//! an instruction that has an effect, or that isn't supported, end there.
//!
//! There's also an example at hand for what the formula gets used with, which is what the method
//! has just been called with. It tells which methods the objects have, so that the formula can rely
//! on that. If another object turns out to have another method, the formula doesn't cover that.

use super::expression::{
    Binary, Call, ExpectedMethod, Expression, Id, Ids, Inputs, NativeCall, PropertyName, Unary,
    bit, ids_in, with_operands,
};
use super::table::{Column, Columns, MAX_VALUES};
use super::{
    ColumnSource, Formula, Loop, MIN_EXPRESSIONS, NO_COLUMN, Next, Step, StepId, UNKNOWN,
    formula_of,
};
use crate::avm2::Class;
use crate::avm2::activation::Activation;
use crate::avm2::globals::effects::Effect;
use crate::avm2::memo::is_same;
use crate::avm2::method::{Method, MethodKind, NativeMethodImpl};
use crate::avm2::multiname::Multiname;
use crate::avm2::object::{Object, TObject, maybe_int_property};
use crate::avm2::op::Op;
use crate::avm2::property::Property;
use crate::avm2::scope::ScopeChain;
use crate::avm2::traits::TraitKind;
use crate::avm2::value::Value;
use crate::avm2::vtable::VTable;

use fnv::FnvHashMap;
use gc_arena::Gc;
use smallvec::SmallVec;
use std::cell::Cell;

/// The most instructions to look at. Those that several ways have in common count once.
const MAX_OPS: usize = 16_000;

/// The most expressions that a formula can have, so that there's a bit for each of them.
const MAX_EXPRESSIONS: usize = Ids::BITS as usize;

/// On how many conditions a way can differ from that of the example, and the most expressions to
/// take note of. Many of those turn out not to be needed. If there are still too many left, it's
/// tried again with the next one of these, which leaves out more of the unusual ways.
const LIMITS: [(usize, usize); 5] = [
    (usize::MAX, IdSet::CAPACITY),
    (3, IdSet::CAPACITY),
    (2, IdSet::CAPACITY),
    (1, IdSet::CAPACITY),
    (usize::MAX, MAX_EXPRESSIONS),
];

/// How many steps there can be until no further ways get looked at.
const MAX_STEPS: usize = 1000;

/// The most expressions that the formula of a method can have to become a part of others.
const MAX_INLINED: u32 = 24;

/// The most conditions that there can be on a way.
const MAX_DEPTH: usize = 100;

/// Stands for the number of the element that a loop has got to. All that can be done with it is to
/// get the element.
const INDEX: Id = Id::MAX;

/// What there is before an instruction. Ways that have the same state go on in the same way.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct State {
    position: usize,

    /// The registers that have been set, in order.
    registers: Vec<(u32, Id)>,

    stack: Vec<Id>,
    scopes: Vec<Id>,

    /// On how many more conditions the way can differ from that of the example.
    turns_left: usize,
}

/// What's known about an expression.
struct Info<'gc> {
    /// What it comes to for the example, if that can be worked out.
    example: Option<Value<'gc>>,

    depends_on_element: bool,

    /// Whether it depends on something else that can change, other than what the element has.
    depends_on_others: bool,

    is_boolean: bool,
}

/// Any of the expressions that there are before those that aren't needed have been left out.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct IdSet([Ids; 4]);

impl IdSet {
    const CAPACITY: usize = 4 * MAX_EXPRESSIONS;

    fn of(id: Id) -> Self {
        let mut ids = Self::default();
        ids.add(id);
        ids
    }

    fn add(&mut self, id: Id) {
        let id = id as usize;
        self.0[id / MAX_EXPRESSIONS] |= 1 << (id % MAX_EXPRESSIONS);
    }

    fn add_all(&mut self, others: &Self) {
        for (ids, others) in self.0.iter_mut().zip(others.0) {
            *ids |= others;
        }
    }

    fn contains(&self, id: Id) -> bool {
        let id = id as usize;
        self.0[id / MAX_EXPRESSIONS] >> (id % MAX_EXPRESSIONS) & 1 != 0
    }

    fn iter(&self) -> impl Iterator<Item = Id> {
        (0..Self::CAPACITY as Id).filter(|id| self.contains(*id))
    }

    /// Adds everything that these expressions are made from.
    fn with_operands(mut self, expressions: &[Expression<'_>]) -> Self {
        for id in (0..expressions.len() as Id).rev() {
            if self.contains(id) {
                expressions[id as usize].for_each_operand(|operand| self.add(operand));
            }
        }
        self
    }
}

/// A step whose expressions are only those that it uses itself.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Draft<Uses> {
    uses: Uses,
    next: Next,
}

/// What has to be worked out on a way until its next step, even if nothing depends on it.
#[derive(Default)]
struct Checks {
    /// Whether objects have the methods that everything after that relies on. Each of these comes
    /// with what has to be worked out before that.
    methods: Vec<(IdSet, Id)>,

    /// There could be an error in any of these.
    others: IdSet,
}

struct Translator<'t, 'a, 'gc> {
    activation: &'t mut Activation<'a, 'gc>,
    code: &'t [Op<'gc>],

    /// The loop whose body gets translated. Otherwise, it's the whole method.
    in_loop: Option<&'t Loop<'gc>>,

    /// What the formula gets used with, as an example.
    inputs: Inputs<'t, 'gc>,

    expressions: Vec<Expression<'gc>>,
    infos: Vec<Info<'gc>>,
    steps: Vec<Draft<IdSet>>,
    outcomes: Vec<Box<[(u32, Id)]>>,

    visited: FnvHashMap<State, StepId>,
    max_expressions: usize,
    ops_left: usize,
    depth: usize,

    /// Set if some of the ways had to be left out because of the limits.
    is_incomplete: bool,
}

/// Makes a formula for what the body of a loop does with an element, if it does nothing with some of
/// them. The first of the elements that are left is taken as an example.
pub fn translate_loop<'gc>(
    activation: &mut Activation<'_, 'gc>,
    method: Method<'gc>,
    in_loop: &Loop<'gc>,
    element: Value<'gc>,
) -> Option<Formula<'gc>> {
    let inputs = Inputs {
        registers: activation.registers(method),
        element,
        scope: activation.outer_scope(),
        reads: None,
    };
    let code = &method.get_verified_info().parsed_code;
    translate(activation, code, Some(in_loop), inputs, in_loop.body)
}

/// Makes a formula for what a method returns, if it has no effect in some cases at least. It has
/// just been called with the given receiver and arguments.
pub fn translate_method<'gc>(
    activation: &mut Activation<'_, 'gc>,
    method: Method<'gc>,
    scope: ScopeChain<'gc>,
    registers: &[Cell<Value<'gc>>],
) -> Option<Formula<'gc>> {
    if method.is_variadic() || method.needs_arguments_object() {
        return None;
    }

    let inputs = Inputs {
        registers,
        element: Value::Undefined,
        scope,
        reads: None,
    };
    let code = &method.get_verified_info().parsed_code;
    translate(activation, code, None, inputs, 0)
}

/// Makes a formula for everything that can come after the instruction at the given position.
fn translate<'gc>(
    activation: &mut Activation<'_, 'gc>,
    code: &[Op<'gc>],
    in_loop: Option<&Loop<'gc>>,
    inputs: Inputs<'_, 'gc>,
    position: usize,
) -> Option<Formula<'gc>> {
    for (max_turns, max_expressions) in LIMITS {
        let mut translator = Translator {
            activation: &mut *activation,
            code,
            in_loop,
            inputs,
            expressions: Vec::new(),
            infos: Vec::new(),
            steps: vec![Draft {
                uses: IdSet::default(),
                next: Next::Unknown,
            }],
            outcomes: Vec::new(),
            visited: Default::default(),
            max_expressions,
            ops_left: MAX_OPS,
            depth: 0,
            is_incomplete: false,
        };
        let start = translator.follow(State {
            position,
            turns_left: max_turns,
            ..Default::default()
        });
        if start == UNKNOWN {
            return None;
        }
        if translator.is_incomplete && max_expressions > MAX_EXPRESSIONS {
            continue;
        }
        if let Some(steps) = translator.leave_out_unused(start) {
            return translator.into_formula(&steps);
        }
    }
    None
}

impl<'gc> Translator<'_, '_, 'gc> {
    /// Leaves out all expressions and steps that the first step has nothing to do with. Returns the
    /// other steps, which end with the first one, or `None` if they still need too many expressions.
    fn leave_out_unused(&mut self, start: StepId) -> Option<Vec<Draft<Ids>>> {
        // Steps always come after those that they lead to
        let mut is_used = vec![false; self.steps.len()];
        is_used[start as usize] = true;
        let mut used = IdSet::default();
        let mut used_outcomes = vec![false; self.outcomes.len()];
        for (id, draft) in self.steps.iter().enumerate().rev() {
            if !is_used[id] {
                continue;
            }
            used.add_all(&draft.uses);
            match draft.next {
                Next::Test {
                    if_true, if_false, ..
                } => {
                    is_used[if_true as usize] = true;
                    is_used[if_false as usize] = true;
                }
                Next::Skip(outcome) => used_outcomes[outcome as usize] = true,
                Next::Return(_) | Next::Unknown => {}
            }
        }

        // The numbers of the other outcomes stay, but nothing gets there
        for (outcome, is_used) in self.outcomes.iter_mut().zip(used_outcomes) {
            if !is_used {
                *outcome = Default::default();
            }
            outcome.iter().for_each(|(_, id)| used.add(*id));
        }

        let used = used.with_operands(&self.expressions);
        let mut new_ids = vec![0; self.expressions.len()];
        let mut count = 0;
        for id in used.iter() {
            new_ids[id as usize] = count;
            count += 1;
        }
        if count as usize > MAX_EXPRESSIONS {
            return None;
        }
        let new = |id: Id| new_ids[id as usize];

        let mc = self.activation.gc();
        let expressions = used.iter().map(|id| self.expressions[id as usize]);
        self.expressions = expressions.map(|e| e.with_new_operands(new, mc)).collect();
        let mut is_kept = (0..self.infos.len() as Id).map(|id| used.contains(id));
        self.infos.retain(|_| is_kept.next().unwrap_or(false));
        for (_, id) in self.outcomes.iter_mut().flatten() {
            *id = new(*id);
        }

        let mut new_steps = vec![UNKNOWN; self.steps.len()];
        let mut steps = Vec::new();
        for (id, draft) in self.steps.iter().enumerate() {
            if !is_used[id] && id != UNKNOWN as usize {
                continue;
            }
            new_steps[id] = steps.len() as StepId;
            let new_step = |id: StepId| new_steps[id as usize];
            steps.push(Draft {
                uses: draft.uses.iter().fold(0, |ids, id| ids | bit(new(id))),
                next: match draft.next {
                    Next::Test {
                        condition,
                        if_true,
                        if_false,
                    } => Next::Test {
                        condition: new(condition),
                        if_true: new_step(if_true),
                        if_false: new_step(if_false),
                    },
                    Next::Return(id) => Next::Return(new(id)),
                    next => next,
                },
            });
        }
        Some(steps)
    }

    /// The first step is the last one of these.
    fn into_formula(self, steps: &[Draft<Ids>]) -> Option<Formula<'gc>> {
        if self.is_influenced_by_earlier_elements(steps) {
            return None;
        }

        let all = 0..self.infos.len() as Id;
        let context = all.filter(|id| !self.info(*id).depends_on_element);
        let context = context.fold(0, |ids, id| ids | bit(id));
        let (columns, column_of) = self.find_columns(steps);
        let start = (steps.len() - 1) as StepId;
        let steps: Box<[Step]> = (steps.iter().map(|draft| {
            let mut step = Step {
                needs: with_operands(&self.expressions, draft.uses),
                needs_beside_row: 0,
                columns: 0,
                condition_column: NO_COLUMN,
                next: draft.next,
            };
            if !columns.is_empty() {
                self.use_columns(&mut step, draft.uses, &columns, &column_of);
            }
            step
        }))
        .collect();
        let size = steps
            .iter()
            .fold(0, |ids, step| ids | step.needs)
            .count_ones();
        Some(Formula {
            is_worth_keeping: size >= MIN_EXPRESSIONS,
            context,
            start,
            steps,
            columns: columns.into(),
            column_of: column_of.into(),
            expressions: self.expressions.into(),
            outcomes: self.outcomes.into(),
        })
    }

    /// Whether it's enough to know the element to work this out, and how it's going to change.
    fn is_about_element(&self, id: Id) -> bool {
        let info = self.info(id);
        let is_element = matches!(self.expressions[id as usize], Expression::Element);
        info.depends_on_element && !info.depends_on_others && !is_element
    }

    /// Finds what rows of a table could have columns for. Those are the largest expressions that are
    /// only about the element. Returns them along with the column of each expression.
    fn find_columns(&self, steps: &[Draft<Ids>]) -> (Vec<ColumnSource>, Vec<u8>) {
        let mut used = 0;
        let mut used_as_values = 0;
        for draft in steps {
            used |= draft.uses;
            let condition = match draft.next {
                Next::Test { condition, .. } => bit(condition),
                _ => 0,
            };
            used_as_values |= draft.uses & !condition;
        }
        for id in (0..self.expressions.len() as Id).rev() {
            if used & bit(id) != 0 && !self.is_about_element(id) {
                let operands = self.expressions[id as usize].operands();
                used |= operands;
                used_as_values |= operands;
            }
        }

        let mut columns = Vec::new();
        let mut column_of = vec![NO_COLUMN; self.expressions.len()];
        let mut values = 0;
        for id in ids_in(used).filter(|id| self.is_about_element(*id)) {
            let is_condition = self.info(id).is_boolean || used_as_values & bit(id) == 0;
            // If there are too many, the others have to be worked out each time
            if columns.len() >= Columns::BITS as usize || (!is_condition && values >= MAX_VALUES) {
                continue;
            }
            let column = if is_condition {
                Column::Condition
            } else {
                values += 1;
                Column::Value(values as u8 - 1)
            };
            column_of[id as usize] = columns.len() as u8;
            columns.push(ColumnSource {
                id,
                column,
                needs: with_operands(&self.expressions, bit(id)),
            });
        }
        (columns, column_of)
    }

    /// Finds out what a step needs if some of it can be found in columns.
    fn use_columns(&self, step: &mut Step, uses: Ids, columns: &[ColumnSource], column_of: &[u8]) {
        let mut condition = None;
        if let Next::Test { condition: id, .. } = step.next {
            let index = column_of[id as usize];
            if index != NO_COLUMN && columns[index as usize].column == Column::Condition {
                step.condition_column = index;
                condition = Some(id);
            }
        }

        let mut needs = uses;
        for id in (0..self.expressions.len() as Id).rev() {
            if needs & bit(id) == 0 {
                continue;
            }
            match column_of[id as usize] {
                NO_COLUMN => {
                    step.needs_beside_row |= bit(id);
                    needs |= self.expressions[id as usize].operands();
                }
                index => {
                    step.columns |= 1 << index;
                    // The condition doesn't have to be taken out of the row
                    if condition != Some(id) {
                        step.needs_beside_row |= bit(id);
                    }
                }
            }
        }
    }

    /// Whether what a loop does with an element could depend on something that it has remembered
    /// from one that it does nothing else with.
    fn is_influenced_by_earlier_elements(&self, steps: &[Draft<Ids>]) -> bool {
        let from_outcomes = self.outcomes.iter().flatten().map(|(_, id)| bit(*id));
        let uses = (steps.iter().map(|step| step.uses)).chain(from_outcomes);
        let uses = with_operands(&self.expressions, uses.fold(0, |ids, id| ids | id));

        let is_set = |register: u32| self.outcomes.iter().flatten().any(|(r, _)| *r == register);
        ids_in(uses).any(|id| match self.expressions[id as usize] {
            Expression::Register(register) => is_set(register),
            _ => false,
        })
    }

    /// Translates everything that comes after the given state. Returns the first step of that.
    fn follow(&mut self, mut state: State) -> StepId {
        if let Some(step) = self.visited.get(&state) {
            return *step;
        }
        if self.depth >= MAX_DEPTH || self.steps.len() >= MAX_STEPS {
            self.is_incomplete = true;
            return UNKNOWN;
        }

        // It could be a loop that gets back to this. There's no formula for that.
        let start = state.clone();
        self.visited.insert(start.clone(), UNKNOWN);
        let expressions_before = self.expressions.len();
        let steps_before = (self.steps.len(), self.outcomes.len());

        self.depth += 1;
        let mut checks = Checks::default();
        let draft = self.follow_until_condition(&mut state, &mut checks);
        self.depth -= 1;

        let has_steps = (self.steps.len(), self.outcomes.len()) != steps_before;
        if draft.is_none() && !has_steps {
            self.forget_expressions(expressions_before);
        }

        let step = match draft {
            Some(draft) => {
                let draft = self.with_checks(draft, checks);
                self.step(draft)
            }
            None => UNKNOWN,
        };
        self.visited.insert(start, step);
        step
    }

    /// Adds everything that has to be worked out before a step.
    fn with_checks(&mut self, mut draft: Draft<IdSet>, checks: Checks) -> Draft<IdSet> {
        draft.uses.add_all(&checks.others);
        for (mut uses, has_method) in checks.methods.into_iter().rev() {
            uses.add(has_method);

            // The expressions of a step are worked out in order. So this can be the same step if that
            // gets to this one first
            let known = uses.with_operands(&self.expressions);
            let needs = draft.uses.with_operands(&self.expressions);
            let mut later = needs.iter().filter(|id| !known.contains(*id));
            if later.all(|id| id > has_method) {
                draft.uses.add_all(&uses);
            } else {
                let next = Next::Test {
                    condition: has_method,
                    if_true: self.step(draft),
                    if_false: UNKNOWN,
                };
                draft = Draft { uses, next };
            }
        }
        draft
    }

    /// Makes room for other expressions than those that weren't there before.
    fn forget_expressions(&mut self, count: usize) {
        self.expressions.truncate(count);
        self.infos.truncate(count);
        self.visited.retain(|state, _| {
            let registers = state.registers.iter().map(|(_, id)| id);
            let mut ids = registers.chain(&state.stack).chain(&state.scopes);
            ids.all(|id| *id == INDEX || (*id as usize) < count)
        });
    }

    /// Returns the step that comes next, or `None` if that isn't known. This takes note of what else
    /// has to be worked out until then.
    fn follow_until_condition(
        &mut self,
        state: &mut State,
        checks: &mut Checks,
    ) -> Option<Draft<IdSet>> {
        loop {
            if let Some(in_loop) = self.in_loop
                && state.position == in_loop.header
            {
                return state.stack.is_empty().then(|| self.skip(state));
            }

            if self.ops_left == 0 {
                self.is_incomplete = true;
                return None;
            }
            self.ops_left -= 1;
            let op = *self.code.get(state.position)?;
            state.position += 1;

            match op {
                Op::Jump { offset } => state.position = offset,
                Op::PopJump { offset } => {
                    let value = pop(state)?;
                    self.check(value, checks);
                    state.position = offset;
                }
                Op::IfTrue { offset } => {
                    let condition = pop(state)?;
                    let next = state.position;
                    return self.test(state, condition, offset, next);
                }
                Op::IfFalse { offset } => {
                    let condition = pop(state)?;
                    let next = state.position;
                    return self.test(state, condition, next, offset);
                }
                Op::ReturnValue { return_type } if self.in_loop.is_none() => {
                    let mut value = pop(state)?;
                    if let Some(class) = return_type {
                        value = self.coerced(value, class)?;
                    }
                    for id in std::mem::take(&mut state.stack) {
                        self.check(id, checks);
                    }
                    return Some(Draft {
                        uses: IdSet::of(value),
                        next: Next::Return(value),
                    });
                }
                Op::ReturnVoid { return_type } if self.in_loop.is_none() => {
                    let value = match return_type {
                        Some(class) if class.is_builtin_void() => Value::Undefined,
                        Some(class) if class.is_builtin_numeric() => 0.into(),
                        Some(class) if class.is_builtin_boolean() => false.into(),
                        Some(_) => Value::Null,
                        None => Value::Undefined,
                    };
                    let value = self.constant(value)?;
                    for id in std::mem::take(&mut state.stack) {
                        self.check(id, checks);
                    }
                    return Some(Draft {
                        uses: IdSet::of(value),
                        next: Next::Return(value),
                    });
                }
                op => {
                    let executed = self.execute(op, state, checks);
                    if executed.is_none() {
                        tracing::debug!("There's no formula for {op:?} at {}", state.position - 1);
                    }
                    executed?;
                }
            }
        }
    }

    fn test(
        &mut self,
        state: &State,
        condition: Id,
        if_true: usize,
        if_false: usize,
    ) -> Option<Draft<IdSet>> {
        if let Expression::Constant(value) = self.expressions[condition as usize] {
            let position = if value.coerce_to_boolean() {
                if_true
            } else {
                if_false
            };
            let step = self.follow(State {
                position,
                ..state.clone()
            });
            return (step != UNKNOWN).then(|| self.steps[step as usize]);
        }

        // It's enough to know about what the condition is made from. These are the ones that are the
        // same as the first one, or the opposite of it
        let mut related: SmallVec<[(Id, bool); 4]> = SmallVec::new();
        let mut is_same = true;
        let mut first = condition;
        loop {
            if self.info(first).is_boolean {
                related.push((first, is_same));
            }
            match self.expressions[first as usize] {
                Expression::Unary(Unary::Not, a) => (first, is_same) = (a, !is_same),
                Expression::Unary(Unary::ToBoolean, a) => first = a,
                _ => break,
            }
        }

        // What the example leads to is the most important in case that there's too much to cover
        let example = self.info(condition).example;
        let example = example.is_none_or(|value| value.coerce_to_boolean());
        let values = [self.constant(false.into())?, self.constant(true.into())?];
        let mut steps = [UNKNOWN; 2];
        for outcome in [example, !example] {
            let turns_left = match state.turns_left {
                usize::MAX => usize::MAX,
                0 if outcome != example => break,
                turns_left => turns_left - (outcome != example) as usize,
            };
            let mut next = State {
                position: if outcome { if_true } else { if_false },
                turns_left,
                ..state.clone()
            };
            let registers = next.registers.iter_mut().map(|(_, id)| id);
            for id in registers.chain(&mut next.stack) {
                if let Some((_, is_same)) = related.iter().find(|(known, _)| known == id) {
                    *id = values[(outcome == *is_same) as usize];
                }
            }
            steps[outcome as usize] = self.follow(next);
        }

        let [mut if_false, mut if_true] = steps;
        if !is_same {
            std::mem::swap(&mut if_false, &mut if_true);
        }
        let condition = first;
        if if_true == if_false {
            let mut draft = self.steps[if_true as usize];
            draft.uses.add(condition);
            return (if_true != UNKNOWN).then_some(draft);
        }
        let next = Next::Test {
            condition,
            if_true,
            if_false,
        };
        Some(Draft {
            uses: IdSet::of(condition),
            next,
        })
    }

    /// The loop goes on to the next element without having done anything else than setting registers.
    fn skip(&mut self, state: &State) -> Draft<IdSet> {
        let registers: Box<[_]> = state.registers.as_slice().into();
        let known = self.outcomes.iter().position(|o| *o == registers);
        let outcome = known.unwrap_or_else(|| {
            self.outcomes.push(registers);
            self.outcomes.len() - 1
        });
        Draft {
            uses: IdSet::default(),
            next: Next::Skip(outcome as u16),
        }
    }

    fn step(&mut self, draft: Draft<IdSet>) -> StepId {
        let known = self.steps.iter().position(|step| *step == draft);
        known.unwrap_or_else(|| {
            self.steps.push(draft);
            self.steps.len() - 1
        }) as StepId
    }

    /// Takes note of an expression having to be worked out, even if nothing depends on it.
    fn check(&self, id: Id, checks: &mut Checks) {
        self.expressions[id as usize].for_each_operand(|_| checks.others.add(id));
    }

    /// Takes note of an object having to have a method, before anything else is worked out.
    fn check_method(
        &mut self,
        object: Id,
        expected: Gc<'gc, ExpectedMethod<'gc>>,
        checks: &mut Checks,
    ) -> Option<Id> {
        let has_method = self.expression(Expression::HasMethod(object, expected))?;
        if !checks.methods.iter().any(|(_, id)| *id == has_method) {
            let others = std::mem::take(&mut checks.others);
            checks.methods.push((others, has_method));
        }
        Some(has_method)
    }

    /// Finds out what an instruction would do. Returns `None` if there's no formula for that.
    fn execute(&mut self, op: Op<'gc>, state: &mut State, checks: &mut Checks) -> Option<()> {
        let result = match op {
            Op::CoerceA
            | Op::Debug { .. }
            | Op::DebugFile { .. }
            | Op::DebugLine { .. }
            | Op::Nop => return Some(()),

            Op::PushDouble { value } => self.constant(value.into())?,
            Op::PushFalse => self.constant(false.into())?,
            Op::PushInt { value } => self.constant(value.into())?,
            Op::PushNull => self.constant(Value::Null)?,
            Op::PushString { string } => self.constant(string.into())?,
            Op::PushTrue => self.constant(true.into())?,
            Op::PushUint { value } => self.constant(value.into())?,
            Op::PushUndefined => self.constant(Value::Undefined)?,

            Op::Dup => *state.stack.last()?,
            Op::Swap => {
                let last = state.stack.len().checked_sub(2)?;
                state.stack.swap(last, last + 1);
                return Some(());
            }
            Op::Pop => {
                let value = pop(state)?;
                self.check(value, checks);
                return Some(());
            }

            // What they do in addition is also what the next instruction does
            Op::GetLocal { index } | Op::GetSlotOfLocal { local: index, .. } => {
                self.register(state, index)?
            }
            Op::SetLocal { index } => {
                let value = pop(state)?;
                self.check(value, checks);
                return self.set_register(state, index, value);
            }
            Op::StoreLocal { index } => {
                let value = pop(state)?;
                self.check(value, checks);
                self.set_register(state, index, value)?;
                value
            }
            Op::Kill { index } => {
                let value = self.constant(Value::Undefined)?;
                return self.set_register(state, index, value);
            }
            Op::DecLocal { index }
            | Op::DecLocalI { index }
            | Op::IncLocal { index }
            | Op::IncLocalI { index } => {
                let value = self.register(state, index).filter(|id| *id != INDEX)?;
                let value = match op {
                    Op::DecLocalI { .. } => self.unary(Unary::DecrementInt, value)?,
                    Op::IncLocalI { .. } => self.unary(Unary::IncrementInt, value)?,
                    _ => {
                        let value = self.unary(Unary::ToNumber, value)?;
                        let one = self.constant(1.0.into())?;
                        let is_more = matches!(op, Op::IncLocal { .. });
                        let operation = if is_more {
                            Binary::Add
                        } else {
                            Binary::Subtract
                        };
                        self.binary(operation, value, one)?
                    }
                };
                self.check(value, checks);
                return self.set_register(state, index, value);
            }

            Op::GetOuterScope { index } => self.expression(Expression::OuterScope(index as u32))?,
            Op::GetScopeObject { index } => match self.in_loop {
                Some(_) => self.expression(Expression::ScopeObject(index as u32))?,
                None => *state.scopes.get(index)?,
            },
            Op::PushScope { .. } if self.in_loop.is_none() => {
                let value = pop(state)?;
                // This mustn't be null
                let Expression::Register(0) = self.expressions[value as usize] else {
                    return None;
                };
                state.scopes.push(value);
                return Some(());
            }
            Op::PopScope if self.in_loop.is_none() => {
                return state.scopes.pop().map(|_| ());
            }
            Op::GetScriptGlobals { script } | Op::GetSlotOfGlobals { script, .. }
                if script.is_initialized() =>
            {
                let globals = script.globals(self.activation.context).ok()?;
                self.constant(globals.into())?
            }

            Op::GetSlot { index } => {
                let object = pop(state)?;
                match self.class_in_slot(object, index) {
                    Some(class) => self.constant(class)?,
                    None => {
                        let slot = index as u32;
                        self.expression(Expression::Slot { object, slot })?
                    }
                }
            }
            Op::GetPropertyStatic { multiname } => {
                let object = pop(state)?;
                self.property(object, multiname)?
            }
            Op::GetPropertyFast { .. } => {
                let index = pop(state)?;
                let object = pop(state)?;
                self.expression(Expression::Item { object, index })?
            }
            Op::NextValue => {
                let in_loop = self.in_loop?;
                let (INDEX, list) = (state.stack.pop()?, pop(state)?) else {
                    return None;
                };
                match self.expressions[list as usize] {
                    Expression::Register(r) if r == in_loop.object_register => {
                        self.expression(Expression::Element)?
                    }
                    _ => return None,
                }
            }

            Op::CallMethod {
                index,
                num_args,
                push_return_value,
            } => {
                let arguments = pop_arguments(state, num_args)?;
                let receiver = pop(state)?;
                let value = self.call(receiver, index, arguments, checks)?;
                if !push_return_value {
                    self.check(value, checks);
                    return Some(());
                }
                value
            }
            Op::CallNative {
                method,
                num_args,
                push_return_value,
            } => {
                let arguments = pop_arguments(state, num_args)?;
                let receiver = pop(state)?;
                let value = self.call_native(receiver, method, arguments, None)?;
                if !push_return_value {
                    self.check(value, checks);
                    return Some(());
                }
                value
            }

            Op::Coerce { class } => {
                let value = pop(state)?;
                self.coerced(value, class)?
            }
            Op::AsType { class } => {
                let value = pop(state)?;
                self.expression(Expression::As(value, class))?
            }
            Op::IsType { class } => {
                let value = pop(state)?;
                self.expression(Expression::Is(value, class))?
            }
            Op::CoerceSwapPop { .. }
            | Op::CoerceDSwapPop
            | Op::CoerceISwapPop
            | Op::CoerceUSwapPop => {
                let value = pop(state)?;
                let unused = pop(state)?;
                self.check(unused, checks);
                match op {
                    Op::CoerceSwapPop { class } => self.coerced(value, class)?,
                    Op::CoerceDSwapPop => self.unary(Unary::ToNumber, value)?,
                    Op::CoerceISwapPop => self.unary(Unary::ToInt, value)?,
                    _ => self.unary(Unary::ToUint, value)?,
                }
            }

            op => {
                if let Some(operation) = unary_operation(op) {
                    let value = pop(state)?;
                    self.unary(operation, value)?
                } else {
                    let operation = binary_operation(op)?;
                    let b = pop(state)?;
                    let a = pop(state)?;
                    self.binary(operation, a, b)?
                }
            }
        };

        state.stack.push(result);
        Some(())
    }

    fn register(&mut self, state: &State, index: u32) -> Option<Id> {
        if let Ok(i) = state.registers.binary_search_by_key(&index, |(r, _)| *r) {
            return Some(state.registers[i].1);
        }

        match self.in_loop {
            Some(in_loop) if index == in_loop.index_register => Some(INDEX),
            // The other registers of a method are empty when it starts
            None if index as usize >= self.inputs.registers.len() => {
                self.constant(Value::Undefined)
            }
            _ => self.expression(Expression::Register(index)),
        }
    }

    fn set_register(&mut self, state: &mut State, index: u32, value: Id) -> Option<()> {
        if let Some(in_loop) = self.in_loop
            && (index == in_loop.object_register || index == in_loop.index_register)
        {
            return None;
        }

        match state.registers.binary_search_by_key(&index, |(r, _)| *r) {
            Ok(i) => state.registers[i].1 = value,
            Err(i) => state.registers.insert(i, (index, value)),
        }
        Some(())
    }

    fn info(&self, id: Id) -> &Info<'gc> {
        &self.infos[id as usize]
    }

    fn constant(&mut self, value: Value<'gc>) -> Option<Id> {
        self.expression(Expression::Constant(value))
    }

    fn unary(&mut self, operation: Unary, value: Id) -> Option<Id> {
        let is_redundant = match operation {
            Unary::ToBoolean => self.info(value).is_boolean,
            Unary::ToNumber => self.is_number(value),
            _ => false,
        };
        if is_redundant {
            return Some(value);
        }
        self.expression(Expression::Unary(operation, value))
    }

    /// Whether this can only be a number, going by the operation that it's the result of.
    fn is_number(&self, id: Id) -> bool {
        match self.expressions[id as usize] {
            Expression::Binary(operation, ..) => !operation.is_condition(),
            Expression::Unary(operation, _) => {
                !operation.is_condition() && !matches!(operation, Unary::ToObject | Unary::ToString)
            }
            _ => false,
        }
    }

    fn binary(&mut self, operation: Binary, a: Id, b: Id) -> Option<Id> {
        self.expression(Expression::Binary(operation, a, b))
    }

    fn coerced(&mut self, value: Id, class: Class<'gc>) -> Option<Id> {
        if class.is_builtin_boolean() {
            return self.unary(Unary::ToBoolean, value);
        }
        if let Expression::Slot { .. } = self.expressions[value as usize]
            && self.class_of(value) == Some(class)
        {
            // There's never anything else in that slot
            return Some(value);
        }
        self.expression(Expression::Coerced(value, class))
    }

    /// Reads a property by its name. That's only possible for instances of `Object`, since all other
    /// classes could have traits with that name.
    fn property(&mut self, object: Id, name: Gc<'gc, Multiname<'gc>>) -> Option<Id> {
        if name.has_lazy_component() || !name.valid_dynamic_name() {
            return None;
        }
        let local_name = name.local_name()?;
        let class = self.activation.avm2().class_defs().object;
        let vtable = class.vtable(self.activation.context);
        if vtable.get_trait(&name).is_some() {
            return None;
        }

        let name = PropertyName {
            key: maybe_int_property(local_name),
            place: Default::default(),
        };
        let name = Gc::new(self.activation.gc(), name);
        self.expression(Expression::Property { object, name })
    }

    /// Returns the class that a script has in one of its slots. That never changes.
    fn class_in_slot(&mut self, object: Id, slot: usize) -> Option<Value<'gc>> {
        let Expression::Constant(Value::Object(globals)) = self.expressions[object as usize] else {
            return None;
        };
        if !globals.instance_class().is_script_traits() {
            return None;
        }
        let value = globals.get_slot(slot);
        let Value::Object(Object::ClassObject(class_object)) = value else {
            return None;
        };

        let definition = class_object.inner_class_definition();
        let globals_class = globals.instance_class();
        let is_own_slot = globals_class.traits().iter().any(|t| match t.kind() {
            TraitKind::Class { class, .. } if *class == definition => matches!(
                globals.vtable().get_trait(&t.name().into()),
                Some(Property::ConstSlot { slot_id } | Property::Slot { slot_id }) if slot_id == slot
            ),
            _ => false,
        });
        is_own_slot.then_some(value)
    }

    fn call(
        &mut self,
        receiver: Id,
        index: usize,
        mut arguments: Vec<Id>,
        checks: &mut Checks,
    ) -> Option<Id> {
        let bound_method = self.vtable_of(receiver)?.get_full_method(index)?;
        let method = bound_method.method;
        if method.is_variadic() || method.needs_arguments_object() {
            return None;
        }

        method.resolve_info(self.activation).ok()?;
        let signature = method.resolved_param_config();
        if arguments.len() > signature.len() {
            return None;
        }
        for (i, parameter) in signature.iter().enumerate() {
            let mut argument = match arguments.get(i) {
                Some(argument) => *argument,
                None => self.constant(parameter.default_value?)?,
            };
            if let Some(class) = parameter.param_type {
                argument = self.coerced(argument, class)?;
            }
            if i < arguments.len() {
                arguments[i] = argument;
            } else {
                arguments.push(argument);
            }
        }

        let expected = ExpectedMethod { index, method };
        if let MethodKind::Native { native_method, .. } = method.method_kind() {
            return self.call_native(receiver, *native_method, arguments, Some(expected));
        }

        let formula = match method.formula() {
            Some(formula) => formula,
            // It needs a real example too
            None if self.info(receiver).example.is_none_or(is_nothing) => return None,
            None => {
                let ids = std::iter::once(&receiver).chain(&arguments);
                let example = ids.map(|id| self.info(*id).example.map(Cell::new));
                let example = example.collect::<Option<Vec<_>>>()?;
                formula_of(self.activation, bound_method, &example)?
            }
        };
        if can_inline(&formula) {
            // Other objects could have another method, and then there's no telling whether they have
            // the slots that this one needs. That can't happen with a constant
            if !matches!(self.expressions[receiver as usize], Expression::Constant(_)) {
                let expected = Gc::new(self.activation.gc(), expected);
                self.check_method(receiver, expected, checks)?;
            }
            return self.inline(&formula, receiver, &arguments, checks);
        }

        let call = Call {
            receiver,
            arguments: arguments.into(),
            expected,
            formula,
        };
        let call = Gc::new(self.activation.gc(), call);
        self.expression(Expression::Call(call))
    }

    /// Makes the formula of a small method a part of this one, see `can_inline`.
    fn inline(
        &mut self,
        formula: &Formula<'gc>,
        receiver: Id,
        arguments: &[Id],
        checks: &mut Checks,
    ) -> Option<Id> {
        let step = &formula.steps[formula.start as usize];
        let Next::Return(result) = step.next else {
            return None;
        };

        let mc = self.activation.gc();
        let mut ids = [0; MAX_EXPRESSIONS];
        for id in ids_in(step.needs) {
            let new = |id: Id| ids[id as usize];
            ids[id as usize] = match formula.expressions[id as usize] {
                Expression::Register(0) => receiver,
                Expression::Register(index) => *arguments.get(index as usize - 1)?,
                Expression::HasMethod(object, expected) => {
                    self.check_method(new(object), expected, checks)?
                }
                expression => self.expression(expression.with_new_operands(new, mc))?,
            };
        }

        // There could be an error in something that the result doesn't depend on
        let others = step.needs & !with_operands(&formula.expressions, bit(result));
        for id in ids_in(others) {
            self.check(ids[id as usize], checks);
        }
        Some(ids[result as usize])
    }

    fn call_native(
        &mut self,
        receiver: Id,
        function: NativeMethodImpl,
        arguments: Vec<Id>,
        expected: Option<ExpectedMethod<'gc>>,
    ) -> Option<Id> {
        if let ([argument], Some(operation)) = (&*arguments, Unary::of_function(function))
            && matches!(self.expressions[receiver as usize], Expression::Constant(_))
        {
            let number = self.unary(Unary::ToNumber, *argument)?;
            return self.unary(operation, number);
        }

        let effect = self.activation.avm2().memos.effect_of(function)?;
        let (reads_receiver, reads_prototypes) = match effect {
            Effect::Nothing => (false, false),
            Effect::ReadsOnlyReceiver => (true, false),
            Effect::ReadsReceiver => (true, true),
            _ => return None,
        };
        let call = NativeCall {
            receiver,
            arguments: arguments.into(),
            function,
            reads_receiver,
            reads_prototypes,
            expected,
        };
        let call = Gc::new(self.activation.gc(), call);
        self.expression(Expression::NativeCall(call))
    }

    /// The vtable that an object is expected to have.
    fn vtable_of(&mut self, id: Id) -> Option<VTable<'gc>> {
        match self.info(id).example {
            example if example.is_none_or(is_nothing) => {
                // Only the class object knows about the scopes of the methods
                let class = self.class_of(id).filter(|class| !class.is_interface())?;
                Some(class.class_object()?.instance_vtable())
            }
            example => Some(example?.vtable(self.activation)),
        }
    }

    /// The type that the instructions rely on a value to have, as far as that's known.
    fn class_of(&mut self, id: Id) -> Option<Class<'gc>> {
        match self.expressions[id as usize] {
            Expression::As(_, class) | Expression::Coerced(_, class) => Some(class),
            Expression::Call(call) => call.expected.method.resolved_return_type(),
            Expression::Slot { object, slot } => {
                let mut class = self.vtable_of(object)?.slot_class(slot as usize)?;
                class.get_class(self.activation).ok()?
            }
            _ => None,
        }
    }

    /// Adds an expression, unless there's one like that already.
    fn expression(&mut self, expression: Expression<'gc>) -> Option<Id> {
        let known = (self.expressions.iter()).position(|e| is_same_expression(e, &expression));
        if let Some(id) = known {
            return Some(id as Id);
        }

        let mut operands: SmallVec<[Id; 8]> = SmallVec::new();
        expression.for_each_operand(|id| operands.push(id));
        let operands_are =
            |condition: &dyn Fn(Id) -> bool| operands.iter().all(|id| condition(*id));
        let has_example = operands_are(&|id| self.info(id).example.is_some());
        let is_constant = !operands.is_empty()
            && operands_are(&|id| matches!(self.expressions[id as usize], Expression::Constant(_)));
        let depends_on_element = matches!(expression, Expression::Element)
            || !operands_are(&|id| !self.info(id).depends_on_element);
        let depends_on_others = match expression {
            Expression::Register(_) | Expression::OuterScope(_) | Expression::ScopeObject(_) => {
                true
            }
            // These read something, which isn't what the element has
            Expression::Slot { .. }
            | Expression::Property { .. }
            | Expression::Item { .. }
            | Expression::Call(_)
            | Expression::NativeCall(_)
                if !depends_on_element =>
            {
                true
            }
            _ => !operands_are(&|id| !self.info(id).depends_on_others),
        };

        let infos = &self.infos;
        let example_of = |id: Id| infos[id as usize].example.unwrap_or(Value::Undefined);
        let mut example = None;
        if has_example {
            let put = |value| example = Some(value);
            expression.work_out(example_of, &self.inputs, self.activation, put);
        }

        // Only these can't come to something else later on
        let is_operation = matches!(
            expression,
            Expression::Binary(..) | Expression::Coerced(..) | Expression::Unary(..)
        );
        let is_native_call = matches!(expression, Expression::NativeCall(_));
        if (is_operation || is_native_call) && has_example && example.is_none() {
            // It's one that isn't supported for this type, like putting strings together
            return None;
        }
        if is_constant
            && is_operation
            && let Some(value) = example
        {
            return self.constant(value);
        }

        if self.expressions.len() >= self.max_expressions {
            self.is_incomplete = true;
            return None;
        }
        let id = self.expressions.len() as Id;
        self.expressions.push(expression);
        self.infos.push(Info {
            example,
            depends_on_element,
            depends_on_others,
            is_boolean: false,
        });
        self.infos[id as usize].is_boolean = self.is_boolean(id);
        Some(id)
    }

    /// Whether this can't be anything else than `true` or `false`.
    fn is_boolean(&mut self, id: Id) -> bool {
        match self.expressions[id as usize] {
            Expression::Constant(value) => matches!(value, Value::Bool(_)),
            Expression::Unary(operation, _) => operation.is_condition(),
            Expression::Binary(operation, ..) => operation.is_condition(),
            Expression::Is(..) | Expression::HasMethod(..) => true,
            Expression::Call(_) | Expression::Slot { .. } => {
                let class = self.class_of(id);
                class.is_some_and(|class| class.is_builtin_boolean())
            }
            _ => false,
        }
    }
}

/// Whether a method is small and always goes the same way.
fn can_inline(formula: &Formula<'_>) -> bool {
    let step = &formula.steps[formula.start as usize];
    matches!(step.next, Next::Return(_))
        && step.needs.count_ones() <= MAX_INLINED
        && !ids_in(step.needs).any(|id| {
            matches!(
                formula.expressions[id as usize],
                Expression::OuterScope(_) | Expression::ScopeObject(_)
            )
        })
}

fn is_nothing(value: Value<'_>) -> bool {
    matches!(value, Value::Null | Value::Undefined)
}

fn pop(state: &mut State) -> Option<Id> {
    state.stack.pop().filter(|id| *id != INDEX)
}

fn pop_arguments(state: &mut State, count: u32) -> Option<Vec<Id>> {
    let start = state.stack.len().checked_sub(count as usize)?;
    let arguments = state.stack.split_off(start);
    (!arguments.contains(&INDEX)).then_some(arguments)
}

fn is_same_expression<'gc>(a: &Expression<'gc>, b: &Expression<'gc>) -> bool {
    match (a, b) {
        (Expression::Constant(a), Expression::Constant(b)) => {
            // Numbers can have several forms, which later instructions could treat differently
            std::mem::discriminant(a) == std::mem::discriminant(b) && is_same(*a, *b)
        }
        (Expression::Register(a), Expression::Register(b)) => a == b,
        (Expression::Element, Expression::Element) => true,
        (Expression::OuterScope(a), Expression::OuterScope(b)) => a == b,
        (Expression::ScopeObject(a), Expression::ScopeObject(b)) => a == b,
        (Expression::Slot { object: a, slot: i }, Expression::Slot { object: b, slot: j }) => {
            (a, i) == (b, j)
        }
        (
            Expression::Property { object: a, name: i },
            Expression::Property { object: b, name: j },
        ) => a == b && i.key == j.key,
        (
            Expression::Item {
                object: a,
                index: i,
            },
            Expression::Item {
                object: b,
                index: j,
            },
        ) => (a, i) == (b, j),
        (Expression::Unary(o, a), Expression::Unary(p, b)) => (o, a) == (p, b),
        (Expression::Binary(o, a, b), Expression::Binary(p, c, d)) => (o, a, b) == (p, c, d),
        (Expression::HasMethod(a, m), Expression::HasMethod(b, n)) => a == b && **m == **n,
        (Expression::Coerced(a, c), Expression::Coerced(b, d))
        | (Expression::Is(a, c), Expression::Is(b, d))
        | (Expression::As(a, c), Expression::As(b, d)) => a == b && c == d,
        (Expression::Call(a), Expression::Call(b)) => {
            (a.receiver, &a.arguments) == (b.receiver, &b.arguments) && a.expected == b.expected
        }
        (Expression::NativeCall(a), Expression::NativeCall(b)) => {
            (a.receiver, &a.arguments) == (b.receiver, &b.arguments)
                && std::ptr::fn_addr_eq(a.function, b.function)
                && a.expected == b.expected
        }
        _ => false,
    }
}

fn unary_operation(op: Op<'_>) -> Option<Unary> {
    Some(match op {
        Op::BitNot => Unary::BitNot,
        Op::CoerceB => Unary::ToBoolean,
        Op::CoerceD => Unary::ToNumber,
        Op::CoerceI => Unary::ToInt,
        Op::CoerceO => Unary::ToObject,
        Op::CoerceS => Unary::ToString,
        Op::CoerceU => Unary::ToUint,
        Op::Decrement => Unary::Decrement,
        Op::DecrementI => Unary::DecrementInt,
        Op::Increment => Unary::Increment,
        Op::IncrementI => Unary::IncrementInt,
        Op::Negate => Unary::Negate,
        Op::NegateI => Unary::NegateInt,
        Op::Not => Unary::Not,
        _ => return None,
    })
}

fn binary_operation(op: Op<'_>) -> Option<Binary> {
    Some(match op {
        Op::Add { .. } => Binary::Add,
        Op::AddI => Binary::AddInt,
        Op::BitAnd => Binary::BitAnd,
        Op::BitOr => Binary::BitOr,
        Op::BitXor => Binary::BitXor,
        Op::Divide => Binary::Divide,
        Op::Equals => Binary::Equals,
        Op::GreaterEquals => Binary::GreaterEquals,
        Op::GreaterThan => Binary::Greater,
        Op::LessEquals => Binary::LessEquals,
        Op::LessThan => Binary::Less,
        Op::LShift => Binary::ShiftLeft,
        Op::Modulo => Binary::Modulo,
        Op::Multiply => Binary::Multiply,
        Op::MultiplyI => Binary::MultiplyInt,
        Op::RShift => Binary::ShiftRight,
        Op::StrictEquals => Binary::StrictEquals,
        Op::Subtract { .. } => Binary::Subtract,
        Op::SubtractI => Binary::SubtractInt,
        Op::URShift => Binary::ShiftRightUnsigned,
        _ => return None,
    })
}
