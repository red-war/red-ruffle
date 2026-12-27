//! What formulas are made of, see `avm2::formula`

use super::Formula;
use crate::avm2::Class;
use crate::avm2::activation::Activation;
use crate::avm2::dynamic_map::{DynamicKey, Place};
use crate::avm2::function::FunctionArgs;
use crate::avm2::globals::math;
use crate::avm2::index::ArrayIndex;
use crate::avm2::memo::Part;
use crate::avm2::method::{Method, NativeMethodImpl};
use crate::avm2::object::{Object, TObject};
use crate::avm2::scope::ScopeChain;
use crate::avm2::value::Value;
use crate::avm2::vtable::ClassBoundMethod;
use crate::ecma_conversions::{f64_to_wrapping_i32, f64_to_wrapping_u32};

use gc_arena::{Collect, Gc, Mutation};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};

/// The position of an expression in its formula. The operands of an expression always come before it.
pub type Id = u16;

/// Has a bit for each of the expressions.
pub type Ids = u128;

pub fn bit(id: Id) -> Ids {
    1 << id
}

/// Goes through the expressions in an order that has operands come first.
#[inline(always)]
pub fn ids_in(ids: Ids) -> impl Iterator<Item = Id> {
    // Processors don't have instructions for all of the bits at once
    let mut halves = [ids as u64, (ids >> 64) as u64];
    std::iter::from_fn(move || {
        let (half, first) = match halves {
            [0, 0] => return None,
            [0, _] => (&mut halves[1], 64),
            _ => (&mut halves[0], 0),
        };
        let id = first + half.trailing_zeros() as Id;
        *half &= *half - 1;
        Some(id)
    })
}

/// Something that can be read or worked out without any effect.
#[derive(Clone, Copy, Collect)]
#[collect(no_drop)]
pub enum Expression<'gc> {
    Constant(Value<'gc>),

    /// What's in a local register. A method finds its receiver and its arguments there.
    Register(u32),

    /// The element that a loop has got to.
    Element,

    OuterScope(u32),

    /// One of the scopes that the method itself has. Only loops can be in the middle of a method.
    ScopeObject(u32),

    Slot {
        object: Id,
        slot: u32,
    },

    /// A property of an instance of the class `Object`, which mustn't be a trait.
    Property {
        object: Id,
        name: Gc<'gc, PropertyName<'gc>>,
    },

    /// An element of a list, or a property of something else, by its index.
    Item {
        object: Id,
        index: Id,
    },

    Unary(Unary, Id),
    Binary(Binary, Id, Id),

    /// What `Value::coerce_to_type` returns.
    Coerced(Id, Class<'gc>),
    Is(Id, Class<'gc>),
    As(Id, Class<'gc>),

    Call(Gc<'gc, Call<'gc>>),
    NativeCall(Gc<'gc, NativeCall<'gc>>),

    /// Whether the object really has the method that something else relies on. This can't be worked
    /// out if it hasn't.
    HasMethod(Id, Gc<'gc, ExpectedMethod<'gc>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Collect)]
#[collect(require_static)]
pub enum Unary {
    ToBoolean,
    ToInt,
    ToNumber,
    ToUint,

    /// Turns `undefined` into `null`.
    ToObject,

    /// Only allows strings, `null` and `undefined`.
    ToString,

    Not,
    BitNot,
    Negate,
    NegateInt,
    Increment,
    IncrementInt,
    Decrement,
    DecrementInt,

    // These have to be given a number, like the functions of the class `Math`
    Absolute,
    Ceil,
    Floor,
    SquareRoot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Collect)]
#[collect(require_static)]
pub enum Binary {
    Add,
    AddInt,
    Subtract,
    SubtractInt,
    Multiply,
    MultiplyInt,
    Divide,
    Modulo,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
    ShiftRightUnsigned,
    Equals,
    StrictEquals,
    Less,
    LessEquals,
    Greater,
    GreaterEquals,
}

/// The name of a dynamic property.
#[derive(Collect)]
#[collect(no_drop)]
pub struct PropertyName<'gc> {
    pub key: DynamicKey<'gc>,

    /// Where it can probably be found.
    pub place: Place,
}

/// A method that an object is expected to have. Others could override it.
#[derive(Clone, Copy, PartialEq, Collect)]
#[collect(no_drop)]
pub struct ExpectedMethod<'gc> {
    /// Where it is in the vtable of the object.
    pub index: usize,
    pub method: Method<'gc>,
}

/// Calls a method that has a formula by itself.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Call<'gc> {
    pub receiver: Id,
    pub arguments: Box<[Id]>,
    pub expected: ExpectedMethod<'gc>,
    pub formula: Gc<'gc, Formula<'gc>>,
}

/// Calls a native function that has no effect.
#[derive(Collect)]
#[collect(no_drop)]
pub struct NativeCall<'gc> {
    pub receiver: Id,
    pub arguments: Box<[Id]>,

    #[collect(require_static)]
    pub function: NativeMethodImpl,

    /// Whether it looks into the receiver, see `Effect::ReadsReceiver`, and into its prototypes.
    pub reads_receiver: bool,
    pub reads_prototypes: bool,

    /// The method that the function belongs to, unless the receiver is known to have it.
    pub expected: Option<ExpectedMethod<'gc>>,
}

/// What a formula depends on.
#[derive(Clone, Copy)]
pub struct Inputs<'a, 'gc> {
    pub registers: &'a [Cell<Value<'gc>>],
    pub element: Value<'gc>,
    pub scope: ScopeChain<'gc>,

    /// Set if somebody has to know what has been read.
    pub reads: Option<&'a Reads<'gc>>,
}

/// Takes note of the parts of objects that get read.
pub struct Reads<'gc> {
    parts: RefCell<SmallVec<[(Object<'gc>, Part); 16]>>,

    /// Whether there's something among them that can change without anybody getting to know.
    is_incomplete: Cell<bool>,
}

impl<'gc> Reads<'gc> {
    pub fn new() -> Self {
        Self {
            parts: Default::default(),
            is_incomplete: Cell::new(false),
        }
    }

    fn note_slot(&self, object: Object<'gc>, slot: usize) {
        self.parts.borrow_mut().push((object, Part::slot(slot)));
    }

    fn note_contents(&self, object: Object<'gc>) {
        match object {
            Object::ArrayObject(_)
            | Object::ClassObject(_)
            | Object::DictionaryObject(_)
            | Object::FunctionObject(_)
            | Object::ScriptObject(_)
            | Object::VectorObject(_) => {
                self.parts.borrow_mut().push((object, Part::CONTENTS));
            }
            _ => self.is_incomplete.set(true),
        }
    }

    /// Returns `None` if it's not possible to get to know about all changes.
    pub fn into_parts(self) -> Option<SmallVec<[(Object<'gc>, Part); 16]>> {
        (!self.is_incomplete.get()).then(|| self.parts.into_inner())
    }
}

/// Adds everything that these expressions are made from.
pub fn with_operands(expressions: &[Expression<'_>], mut ids: Ids) -> Ids {
    for id in (0..expressions.len()).rev() {
        if ids & bit(id as Id) != 0 {
            ids |= expressions[id].operands();
        }
    }
    ids
}

impl<'gc> Expression<'gc> {
    pub fn operands(&self) -> Ids {
        let mut ids = 0;
        self.for_each_operand(|id| ids |= bit(id));
        ids
    }

    pub fn for_each_operand(&self, mut f: impl FnMut(Id)) {
        match self {
            Self::Constant(_)
            | Self::Register(_)
            | Self::Element
            | Self::OuterScope(_)
            | Self::ScopeObject(_) => {}
            Self::Slot { object: a, .. }
            | Self::Property { object: a, .. }
            | Self::HasMethod(a, _)
            | Self::Unary(_, a)
            | Self::Coerced(a, _)
            | Self::Is(a, _)
            | Self::As(a, _) => f(*a),
            Self::Item {
                object: a,
                index: b,
            }
            | Self::Binary(_, a, b) => {
                f(*a);
                f(*b);
            }
            Self::Call(call) => {
                f(call.receiver);
                call.arguments.iter().copied().for_each(f);
            }
            Self::NativeCall(call) => {
                f(call.receiver);
                call.arguments.iter().copied().for_each(f);
            }
        }
    }

    /// The same expression for other operands. The function returns the one to take instead.
    pub fn with_new_operands(&self, new: impl Fn(Id) -> Id, mc: &Mutation<'gc>) -> Self {
        let all_new = |ids: &[Id]| ids.iter().map(|id| new(*id)).collect();
        match *self {
            Self::Constant(_)
            | Self::Register(_)
            | Self::Element
            | Self::OuterScope(_)
            | Self::ScopeObject(_) => *self,
            Self::Slot { object, slot } => Self::Slot {
                object: new(object),
                slot,
            },
            Self::Property { object, name } => Self::Property {
                object: new(object),
                name,
            },
            Self::Item { object, index } => Self::Item {
                object: new(object),
                index: new(index),
            },
            Self::Unary(operation, a) => Self::Unary(operation, new(a)),
            Self::Binary(operation, a, b) => Self::Binary(operation, new(a), new(b)),
            Self::Coerced(value, class) => Self::Coerced(new(value), class),
            Self::Is(value, class) => Self::Is(new(value), class),
            Self::As(value, class) => Self::As(new(value), class),
            Self::HasMethod(object, method) => Self::HasMethod(new(object), method),
            Self::Call(call) => {
                let call = Call {
                    receiver: new(call.receiver),
                    arguments: all_new(&call.arguments),
                    ..*call
                };
                Self::Call(Gc::new(mc, call))
            }
            Self::NativeCall(call) => {
                let call = NativeCall {
                    receiver: new(call.receiver),
                    arguments: all_new(&call.arguments),
                    ..*call
                };
                Self::NativeCall(Gc::new(mc, call))
            }
        }
    }

    /// Works out the value, given those of the operands, and passes it on. Returns `None` if that's
    /// not possible.
    #[inline(always)]
    pub fn work_out(
        &self,
        value_of: impl Fn(Id) -> Value<'gc>,
        inputs: &Inputs<'_, 'gc>,
        activation: &mut Activation<'_, 'gc>,
        put: impl FnOnce(Value<'gc>),
    ) -> Option<()> {
        match self {
            Self::Constant(value) => put(*value),
            Self::Register(index) => put(inputs.registers.get(*index as usize)?.get()),
            Self::Element => put(inputs.element),
            Self::OuterScope(index) => put(inputs.scope.get(*index as usize)?.values()),
            Self::ScopeObject(index) => {
                put(activation.scope_frame().get(*index as usize)?.values());
            }
            Self::Slot { object, slot } => {
                let Value::Object(object) = value_of(*object) else {
                    return None;
                };
                if let Some(reads) = inputs.reads {
                    reads.note_slot(object, *slot as usize);
                }
                put(object.get_slot(*slot as usize));
            }
            Self::Property { object, name } => {
                let Value::Object(object @ Object::ScriptObject(_)) = value_of(*object) else {
                    return None;
                };
                if object.instance_class() != activation.avm2().class_defs().object {
                    return None;
                }
                put(dynamic_property(
                    object,
                    &name.key,
                    &name.place,
                    inputs.reads,
                )?);
            }
            Self::Item { object, index } => {
                put(item(value_of(*object), value_of(*index), inputs.reads)?);
            }
            Self::Unary(operation, a) => return operation.apply(value_of(*a), put),
            Self::Binary(operation, a, b) => {
                return operation.apply(value_of(*a), value_of(*b), put);
            }
            Self::Coerced(value, class) => put(coerced(value_of(*value), *class)?),
            Self::Is(value, class) => put(value_of(*value).is_of_type(*class).into()),
            Self::As(value, class) => {
                let value = value_of(*value);
                let is_of_type = value.is_of_type(*class);
                put(if is_of_type { value } else { Value::Null });
            }
            Self::Call(call) => put(call.result(value_of, inputs.reads, activation)?),
            Self::NativeCall(call) => put(call.result(value_of, inputs.reads, activation)?),
            Self::HasMethod(object, expected) => {
                expected.find(value_of(*object), activation)?;
                put(true.into());
            }
        }
        Some(())
    }
}

impl<'gc> ExpectedMethod<'gc> {
    /// Returns `None` if the object has another method there.
    #[inline(always)]
    fn find(
        &self,
        object: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<&'gc ClassBoundMethod<'gc>> {
        let vtable = match object {
            Value::Null | Value::Undefined => return None,
            Value::Object(object) => object.vtable(),
            value => value.vtable(activation),
        };
        vtable
            .get_full_method(self.index)
            .filter(|found| found.method == self.method)
    }
}

impl<'gc> Call<'gc> {
    #[inline(never)]
    fn result(
        &self,
        value_of: impl Fn(Id) -> Value<'gc>,
        reads: Option<&Reads<'gc>>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        let receiver = value_of(self.receiver);
        let method = self.expected.find(receiver, activation)?;

        let mut registers: SmallVec<[Cell<Value<'gc>>; 6]> = SmallVec::new();
        registers.push(Cell::new(receiver));
        registers.extend(self.arguments.iter().map(|id| Cell::new(value_of(*id))));
        Formula::result(self.formula, &registers, method.scope(), reads, activation)
    }
}

impl<'gc> NativeCall<'gc> {
    #[inline(never)]
    fn result(
        &self,
        value_of: impl Fn(Id) -> Value<'gc>,
        reads: Option<&Reads<'gc>>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Option<Value<'gc>> {
        let receiver = value_of(self.receiver);
        if let Some(expected) = &self.expected {
            expected.find(receiver, activation)?;
        }
        if self.reads_receiver {
            note_ordinary_contents(receiver, self.reads_prototypes, reads)?;
        }

        let arguments: SmallVec<[Value<'gc>; 4]> =
            self.arguments.iter().map(|id| value_of(*id)).collect();
        if !arguments.iter().all(Value::is_primitive) {
            return None;
        }
        (self.function)(activation, receiver, FunctionArgs::from_slice(&arguments)).ok()
    }
}

/// Takes note of everything that a native function could find in this. Returns `None` if there's
/// something special about how to do that.
fn note_ordinary_contents<'gc>(
    value: Value<'gc>,
    reads_prototypes: bool,
    reads: Option<&Reads<'gc>>,
) -> Option<()> {
    let is_ordinary = match value {
        Value::Null | Value::Undefined => false,
        Value::Object(object) => matches!(
            object,
            Object::ArrayObject(_)
                | Object::ClassObject(_)
                | Object::DictionaryObject(_)
                | Object::ScriptObject(_)
                | Object::VectorObject(_)
        ),
        _ => true,
    };
    if !is_ordinary {
        return None;
    }

    if let (Some(reads), Value::Object(object)) = (reads, value) {
        let mut next = Some(object);
        while let Some(object) = next {
            reads.note_contents(object);
            next = object.proto().filter(|_| reads_prototypes);
        }
    }
    Some(())
}

/// Looks for a property that isn't a trait, first in the object and then in its prototypes.
#[inline]
fn dynamic_property<'gc>(
    object: Object<'gc>,
    key: &DynamicKey<'gc>,
    place: &Place,
    reads: Option<&Reads<'gc>>,
) -> Option<Value<'gc>> {
    let base = object.base();
    if let Some(reads) = reads {
        reads.note_contents(object);
    }
    if let Some(property) = base.values().get_from(place, key) {
        return Some(property.value);
    }
    if base.is_sealed() {
        return None;
    }

    let mut next = base.proto();
    while let Some(proto) = next {
        // These can have elements too
        if matches!(proto, Object::ArrayObject(_)) {
            return None;
        }
        if let Some(reads) = reads {
            reads.note_contents(proto);
        }
        if let Some(property) = proto.base().values().get(key) {
            return Some(property.value);
        }
        next = proto.proto();
    }
    Some(Value::Undefined)
}

#[inline]
fn item<'gc>(
    object: Value<'gc>,
    index: Value<'gc>,
    reads: Option<&Reads<'gc>>,
) -> Option<Value<'gc>> {
    let Value::Object(object) = object else {
        return None;
    };
    let index: ArrayIndex = index.try_as_index()?;
    match object {
        Object::ArrayObject(_) | Object::VectorObject(_) => {
            if let Some(reads) = reads {
                reads.note_contents(object);
            }
            object.get_index_property(index)
        }
        Object::DictionaryObject(_) | Object::ScriptObject(_) => {
            let key = object.base().index_key(index)?;
            dynamic_property(object, &key, &Place::default(), reads)
        }
        _ => None,
    }
}

/// The value as a number, if finding that out has no effect and doesn't take long.
#[inline(always)]
fn to_number(value: Value<'_>) -> Option<f64> {
    match value {
        Value::Number(number) => Some(number),
        Value::Integer(number) => Some(number.into()),
        Value::Bool(value) => Some((value as u8).into()),
        Value::Null => Some(0.0),
        Value::Undefined => Some(f64::NAN),
        Value::String(_) | Value::Object(_) => None,
    }
}

#[inline(always)]
fn to_int(value: Value<'_>) -> Option<i32> {
    match value {
        Value::Integer(number) => Some(number),
        value => to_number(value).map(f64_to_wrapping_i32),
    }
}

#[inline(always)]
fn to_uint(value: Value<'_>) -> Option<u32> {
    match value {
        Value::Integer(number) => Some(number as u32),
        value => to_number(value).map(f64_to_wrapping_u32),
    }
}

/// Does the same as `Value::coerce_to_type`, unless that would have an effect or fail.
pub fn coerced<'gc>(value: Value<'gc>, class: Class<'gc>) -> Option<Value<'gc>> {
    if value.has_type_exactly(class) {
        Some(value)
    } else if class.is_builtin_int() {
        Some(to_int(value)?.into())
    } else if class.is_builtin_uint() {
        Some(to_uint(value)?.into())
    } else if class.is_builtin_number() {
        Some(to_number(value)?.into())
    } else if class.is_builtin_boolean() {
        Some(value.coerce_to_boolean().into())
    } else if matches!(value, Value::Null | Value::Undefined) {
        Some(if class.is_builtin_void() {
            Value::Undefined
        } else {
            Value::Null
        })
    } else if class.is_builtin_string() {
        None
    } else if class.is_builtin_object() {
        Some(value)
    } else {
        match value {
            Value::Object(object) if object.is_of_type(class) => Some(value),
            _ => None,
        }
    }
}

impl Unary {
    /// Does the same as the instruction would, and passes on the result.
    #[inline(always)]
    fn apply<'gc>(self, a: Value<'gc>, put: impl FnOnce(Value<'gc>)) -> Option<()> {
        match self {
            Self::ToBoolean => put(a.coerce_to_boolean().into()),
            Self::ToInt => put(to_int(a)?.into()),
            Self::ToNumber => put(to_number(a)?.into()),
            Self::ToUint => put(to_uint(a)?.into()),
            Self::ToObject => put(match a {
                Value::Undefined => Value::Null,
                a => a,
            }),
            Self::ToString => put(match a {
                Value::Undefined | Value::Null => Value::Null,
                Value::String(_) => a,
                _ => return None,
            }),
            Self::Not => put((!a.coerce_to_boolean()).into()),
            Self::BitNot => put((!to_int(a)?).into()),
            Self::Negate => put((-to_number(a)?).into()),
            Self::NegateInt => put(to_int(a)?.wrapping_neg().into()),
            Self::Increment => put(Value::from(to_number(a)? + 1.0).try_promote_number()),
            Self::IncrementInt => put(to_int(a)?.wrapping_add(1).into()),
            Self::Decrement => put(Value::from(to_number(a)? - 1.0).try_promote_number()),
            Self::DecrementInt => put(to_int(a)?.wrapping_sub(1).into()),
            Self::Absolute => put(a.try_as_f64()?.abs().into()),
            Self::Ceil => put(a.try_as_f64()?.ceil().into()),
            Self::Floor => put(a.try_as_f64()?.floor().into()),
            Self::SquareRoot => put(a.try_as_f64()?.sqrt().into()),
        }
        Some(())
    }

    /// The operation that a native function does with its argument, if it's one of these.
    pub fn of_function(function: NativeMethodImpl) -> Option<Self> {
        let operations: [(NativeMethodImpl, Self); 4] = [
            (math::abs, Self::Absolute),
            (math::ceil, Self::Ceil),
            (math::floor, Self::Floor),
            (math::sqrt, Self::SquareRoot),
        ];
        let is_same = |f: &NativeMethodImpl| std::ptr::fn_addr_eq(*f, function);
        let known = operations.into_iter().find(|(f, _)| is_same(f));
        known.map(|(_, operation)| operation)
    }

    pub fn is_condition(self) -> bool {
        matches!(self, Self::Not | Self::ToBoolean)
    }
}

impl Binary {
    /// Does the same as the instruction would, and passes on the result.
    #[inline(always)]
    fn apply<'gc>(self, a: Value<'gc>, b: Value<'gc>, put: impl FnOnce(Value<'gc>)) -> Option<()> {
        let is_less = |a: Value<'gc>, b: Value<'gc>| -> Option<Option<bool>> {
            Some(match (a, b) {
                (Value::Integer(a), Value::Integer(b)) => Some(a < b),
                (a, b) => to_number(a)?
                    .partial_cmp(&to_number(b)?)
                    .map(|order| order.is_lt()),
            })
        };

        match self {
            Self::Add => match (a, b) {
                (Value::Integer(a), Value::Integer(b)) => match a.checked_add(b) {
                    Some(sum) => put(sum.into()),
                    None => put(((a as i64 + b as i64) as f64).into()),
                },
                (a, b) => put((a.try_as_f64()? + b.try_as_f64()?).into()),
            },
            Self::Subtract => match (a, b) {
                (Value::Integer(a), Value::Integer(b)) => match a.checked_sub(b) {
                    Some(difference) => put(difference.into()),
                    None => put(((a as i64 - b as i64) as f64).into()),
                },
                (a, b) => put((to_number(a)? - to_number(b)?).into()),
            },
            Self::Multiply => {
                if let (Value::Integer(a), Value::Integer(b)) = (a, b)
                    && let Some(product) = a.checked_mul(b)
                {
                    put(product.into());
                } else {
                    put((to_number(a)? * to_number(b)?).into());
                }
            }
            Self::Divide => put(Value::from(to_number(a)? / to_number(b)?).try_promote_number()),
            Self::Modulo => put((to_number(a)? % to_number(b)?).into()),
            Self::AddInt => put(to_int(a)?.wrapping_add(to_int(b)?).into()),
            Self::SubtractInt => put(to_int(a)?.wrapping_sub(to_int(b)?).into()),
            Self::MultiplyInt => put(to_int(a)?.wrapping_mul(to_int(b)?).into()),
            Self::BitAnd => put((to_int(a)? & to_int(b)?).into()),
            Self::BitOr => put((to_int(a)? | to_int(b)?).into()),
            Self::BitXor => put((to_int(a)? ^ to_int(b)?).into()),
            Self::ShiftLeft => put((to_int(a)? << (to_uint(b)? & 0x1F)).into()),
            Self::ShiftRight => put((to_int(a)? >> (to_uint(b)? & 0x1F)).into()),
            Self::ShiftRightUnsigned => put((to_uint(a)? >> (to_uint(b)? & 0x1F)).into()),
            Self::Equals => put(equals(a, b)?.into()),
            Self::StrictEquals => put(a.strict_eq(&b).into()),
            Self::Less => put(is_less(a, b)?.unwrap_or(false).into()),
            Self::LessEquals => put((!is_less(b, a)?.unwrap_or(true)).into()),
            Self::Greater => put(is_less(b, a)?.unwrap_or(false).into()),
            Self::GreaterEquals => put((!is_less(a, b)?.unwrap_or(true)).into()),
        }
        Some(())
    }

    pub fn is_condition(self) -> bool {
        matches!(
            self,
            Self::Equals
                | Self::StrictEquals
                | Self::Less
                | Self::LessEquals
                | Self::Greater
                | Self::GreaterEquals
        )
    }
}

/// Does the same as `Value::abstract_eq` for everything that doesn't have to be converted, and that
/// has no idea of its own about being equal.
#[inline]
pub fn equals<'gc>(a: Value<'gc>, b: Value<'gc>) -> Option<bool> {
    if let Some(is_equal) = a.simple_eq(b) {
        return Some(is_equal);
    }
    match (a, b) {
        (Value::Null | Value::Undefined, Value::Null | Value::Undefined) => Some(true),
        (Value::Object(object), Value::Null | Value::Undefined)
        | (Value::Null | Value::Undefined, Value::Object(object)) => {
            has_usual_equality(object).then_some(false)
        }
        (Value::Object(a), Value::Object(b)) => {
            (has_usual_equality(a) && has_usual_equality(b)).then(|| Object::ptr_eq(a, b))
        }
        // No other value is the same as nothing
        (Value::Null | Value::Undefined, _) | (_, Value::Null | Value::Undefined) => Some(false),
        (Value::Bool(_), Value::Integer(_) | Value::Number(_))
        | (Value::Integer(_) | Value::Number(_), Value::Bool(_)) => {
            Some(to_number(a)? == to_number(b)?)
        }
        _ => None,
    }
}

fn has_usual_equality(object: Object<'_>) -> bool {
    !matches!(
        object,
        Object::NamespaceObject(_)
            | Object::QNameObject(_)
            | Object::XmlObject(_)
            | Object::XmlListObject(_)
    )
}
