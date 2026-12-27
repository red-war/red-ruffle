use crate::avm2::Class;
use crate::avm2::formula::Loop;
use crate::avm2::op::Op;
use crate::avm2::search::{Indexing, Search, Wanted};
use crate::avm2::value::Value;

use gc_arena::{Gc, Mutation};

/// The most ops of the body to look at.
const MAX_OPS: usize = 24;

/// Finds loops that look for certain elements of a list, such as
///
/// ```as3
/// for each (var item: Item in items) {
///     if (item.id == id) {
///         …
///     }
/// }
/// ```
///
/// Those that the body does nothing with can then be skipped at once, see
/// `avm2::search`.
///
/// This has to be the last pass, as the others don't know the resulting op.
pub fn find_searches<'gc>(mc: &Mutation<'gc>, code: &mut [Op<'gc>]) {
    for i in 0..code.len() {
        if let Some(search) = find_search(code, i) {
            let search = Gc::new(mc, search);
            code[i] = Op::HasNext2Where { search };
        } else if let Some(in_loop) = find_loop(code, i) {
            let in_loop = Gc::new(mc, in_loop);
            code[i] = Op::HasNext2Unless { in_loop };
        }
    }
}

/// Finds loops over all elements of something. Whether the body does nothing with
/// some of these gets found out later, see `avm2::formula`.
fn find_loop<'gc>(code: &[Op<'gc>], header: usize) -> Option<Loop<'gc>> {
    let Op::HasNext2 {
        object_register,
        index_register,
    } = code[header]
    else {
        return None;
    };
    let Op::IfTrue { offset: body } = *code.get(header + 1)? else {
        return None;
    };
    Some(Loop::new(object_register, index_register, header, body))
}

/// What there is on the stack while the body gets to its first condition.
#[derive(Clone, Copy)]
enum Symbol<'gc> {
    List,
    Index,

    /// An element before anything is known about its type.
    Any,

    Element,
    Slot(usize),
    Other(Wanted<'gc>),
}

fn find_search<'gc>(code: &[Op<'gc>], header: usize) -> Option<Search<'gc>> {
    let Op::HasNext2 {
        object_register,
        index_register,
    } = code[header]
    else {
        return None;
    };
    let Op::IfTrue { offset: body } = *code.get(header + 1)? else {
        return None;
    };

    let mut class: Option<Class<'gc>> = None;
    let mut element_register = None;
    let mut stack = Vec::new();
    let mut position = body;
    for _ in 0..MAX_OPS {
        let op = *code.get(position)?;
        position += 1;

        let mut compared = None;
        match op {
            Op::Jump { offset } => position = offset,
            Op::GetLocal { index } => stack.push(if index == object_register {
                Symbol::List
            } else if index == index_register {
                Symbol::Index
            } else if Some(index) == element_register {
                Symbol::Element
            } else {
                Symbol::Other(Wanted::Local(index))
            }),
            Op::PushInt { value } => {
                stack.push(Symbol::Other(Wanted::Constant(value.into())));
            }
            Op::PushTrue => stack.push(Symbol::Other(Wanted::Constant(true.into()))),
            Op::PushFalse => stack.push(Symbol::Other(Wanted::Constant(false.into()))),
            Op::PushString { string } => {
                let string = Value::String(string.into());
                stack.push(Symbol::Other(Wanted::Constant(string)));
            }
            Op::NextValue => {
                let (Symbol::Index, Symbol::List) = (stack.pop()?, stack.pop()?) else {
                    return None;
                };
                stack.push(Symbol::Any);
            }
            Op::Coerce { class: new_class } => {
                let Symbol::Any = stack.pop()? else {
                    return None;
                };
                class = Some(new_class);
                stack.push(Symbol::Element);
            }
            Op::SetLocal { index } | Op::StoreLocal { index } => {
                let Symbol::Element = *stack.last()? else {
                    return None;
                };
                if matches!(op, Op::SetLocal { .. }) {
                    stack.pop();
                }

                let is_free = index != object_register && index != index_register;
                if !is_free || element_register.is_some_and(|register| register != index) {
                    return None;
                }
                element_register = Some(index);
            }
            Op::GetSlot { index } => {
                let Symbol::Element = stack.pop()? else {
                    return None;
                };
                stack.push(Symbol::Slot(index));
            }
            Op::Equals | Op::StrictEquals => {
                compared = match (stack.pop()?, stack.pop()?) {
                    (Symbol::Slot(slot), Symbol::Other(wanted))
                    | (Symbol::Other(wanted), Symbol::Slot(slot)) => Some((slot, wanted)),
                    _ => return None,
                };
            }
            Op::IfTrue { .. } | Op::IfFalse { .. } => {
                let Symbol::Slot(slot) = stack.pop()? else {
                    return None;
                };
                // The condition is what comes next
                position -= 1;
                compared = Some((slot, Wanted::Constant(true.into())));
            }
            _ => return None,
        }

        if let Some((slot, wanted)) = compared {
            let element_register = element_register?;
            let is_done = |result| does_nothing(code, position, result, header);
            let is_changed =
                matches!(wanted, Wanted::Local(register) if register == element_register);
            if !stack.is_empty() || is_changed || is_done(false) == is_done(true) {
                return None;
            }
            return Some(Search {
                object_register,
                index_register,
                element_register,
                class: class?,
                slot,
                wanted,
                skips_equal: is_done(true),
                indexing: Indexing::new(),
            });
        }
    }

    None
}

/// Whether nothing happens until the given op if there's this condition on the
/// stack.
fn does_nothing(code: &[Op<'_>], mut position: usize, condition: bool, end: usize) -> bool {
    let mut stack = vec![condition];
    for _ in 0..MAX_OPS {
        if position == end {
            return stack.is_empty();
        }

        let Some(op) = code.get(position) else {
            return false;
        };
        position += 1;
        if let Op::Jump { offset } = op {
            position = *offset;
            continue;
        }

        let Some(top) = stack.pop() else {
            return false;
        };
        match op {
            Op::IfTrue { offset } if top => position = *offset,
            Op::IfFalse { offset } if !top => position = *offset,
            Op::PopJump { offset } => position = *offset,
            Op::IfTrue { .. } | Op::IfFalse { .. } | Op::Pop => {}
            Op::Dup => stack.extend([top, top]),
            Op::Not => stack.push(!top),
            Op::CoerceB => stack.push(top),
            _ => return false,
        }
    }

    false
}
