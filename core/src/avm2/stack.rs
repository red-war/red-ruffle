//! Internal representation of the AVM2 value stack

use crate::avm2::method::Method;
use crate::avm2::value::Value;

use gc_arena::collect::Trace;
use gc_arena::{Collect, Gc, Mutation};
use std::cell::Cell;
use std::mem::MaybeUninit;
use std::ops::Range;

const PREALLOCATED_STACK_SIZE: usize = 200000;

/// The global, preallocated value stack. This has little use directly due to
/// the way AVM2 works; to do anything with it, an StackFrame must be
/// obtained first through the `get_stack_slice` method.
///
/// We use this instead of a `Vec<Value>` to allow for obtaining "mutable" (via
/// interior mutability) references to the stack without requiring a mutable
/// borrow on the stack or the `Avm2`.
#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct Stack<'gc>(Gc<'gc, StackData<'gc>>);

struct StackData<'gc> {
    /// Stack data
    stack: Box<[Cell<Value<'gc>>]>,

    /// The number of values currently stored on the stack
    stack_pointer: Cell<usize>,
}

impl<'gc> Stack<'gc> {
    pub fn new(mc: &Mutation<'gc>) -> Self {
        let stack = (0..PREALLOCATED_STACK_SIZE)
            .map(|_| Cell::new(Value::Undefined))
            .collect::<Box<[_]>>();

        Stack(Gc::new(
            mc,
            StackData {
                stack,
                stack_pointer: Cell::new(0),
            },
        ))
    }

    /// Returns a slice of stack data for the specified method
    pub fn get_frame_for_method(&self, method: Method<'gc>) -> StackFrame<'_, 'gc> {
        self.get_frame(method.max_stack() + method.num_locals())
    }

    /// Returns a slice of stack data with the specified size, starting at the
    /// current stack pointer. Stack frames obtained from this method must be
    /// properly disposed of by using the `dispose_stack_frame` method.
    pub fn get_frame(&self, frame_size: usize) -> StackFrame<'_, 'gc> {
        let frame = self.get_used_frame(frame_size);

        // Ensure the StackFrame returned to the caller does not have any
        // old values on it, as these may contain Gc pointers that have already
        // been collected.
        for value in frame.data {
            value.set(Value::Undefined);
        }

        frame
    }

    /// Like `get_frame`, but there can be any old values on it. Values must only be read from it
    /// after they have been written.
    pub fn get_used_frame(&self, frame_size: usize) -> StackFrame<'_, 'gc> {
        let stack_data = &self.0.stack;
        let stack_pointer = &self.0.stack_pointer;

        let subslice = &stack_data[stack_pointer.get()..stack_pointer.get() + frame_size];

        stack_pointer.set(stack_pointer.get() + frame_size);

        StackFrame::for_data(subslice)
    }

    pub fn dispose_stack_frame(self, stack_frame: StackFrame<'_, 'gc>) {
        self.0
            .stack_pointer
            .set(self.0.stack_pointer.get() - stack_frame.data.len());
    }
}

unsafe impl<'gc> Collect<'gc> for StackData<'gc> {
    // SAFETY: The only way to access values on the stack is by using StackFrames
    // obtained from get_stack_frame. StackFrame doesn't implement Collect, so
    // StackFrames from before a collection can't be accessed after the collection.
    fn trace<C: Trace<'gc>>(&self, _cc: &mut C) {
        // There should be no values on the value stack when collection is triggered
        assert_eq!(self.stack_pointer.get(), 0);
    }
}

/// Does the same as `Cell::get`, but always reads the value in two halves.
///
/// Most values have been written right before that, often in halves. Processors take several times as
/// long to read something at once while its parts are still on their way to the memory.
#[inline(always)]
fn read<'gc>(cell: &Cell<Value<'gc>>) -> Value<'gc> {
    const { assert!(size_of::<Value>() == size_of::<[MaybeUninit<u64>; 2]>()) };
    let halves = cell.as_ptr().cast::<MaybeUninit<u64>>();
    // SAFETY: This is as large as a value, and has the same alignment. Nobody writes to the cell in the
    // meantime. The accesses are only volatile to keep the compiler from joining them.
    unsafe {
        std::mem::transmute::<[MaybeUninit<u64>; 2], Value<'gc>>([
            halves.read_volatile(),
            halves.add(1).read_volatile(),
        ])
    }
}

/// Does the same as `Cell::set`, but always writes the value in two halves.
///
/// The compiler leaves out what's unused otherwise, such as most of a `bool`. That's no problem in
/// itself, but the one who reads the value next has to wait then, just like above.
#[inline(always)]
fn write<'gc>(cell: &Cell<Value<'gc>>, value: Value<'gc>) {
    let target = cell.as_ptr().cast::<MaybeUninit<u64>>();
    // SAFETY: This is as large as a value, and has the same alignment. There are no references to what's
    // in the cell. The accesses are only volatile to have the compiler do them like this.
    unsafe {
        let halves = std::mem::transmute::<Value<'gc>, [MaybeUninit<u64>; 2]>(value);
        target.write_volatile(halves[0]);
        target.add(1).write_volatile(halves[1]);
    }
}

/// A stack frame for a particular method. Despite its name, this stores both
/// method locals and method stack.
pub struct StackFrame<'a, 'gc> {
    data: &'a [Cell<Value<'gc>>],
    stack_pointer: Cell<usize>,
}

impl<'a, 'gc> StackFrame<'a, 'gc> {
    pub fn empty() -> StackFrame<'a, 'gc> {
        Self {
            data: &[],
            stack_pointer: Cell::new(0),
        }
    }

    fn for_data(data: &'a [Cell<Value<'gc>>]) -> StackFrame<'a, 'gc> {
        Self {
            data,
            stack_pointer: Cell::new(0),
        }
    }

    /// Push a value onto the operand stack.
    #[inline(always)]
    pub fn push(&self, value: Value<'gc>) {
        write(self.entry(self.stack_pointer.get()), value);
        self.stack_pointer.set(self.stack_pointer.get() + 1);
    }

    #[inline(always)]
    fn entry(&self, index: usize) -> &'a Cell<Value<'gc>> {
        debug_assert!(index < self.data.len());
        // SAFETY: Native functions have a fixed number of arguments. For all others, the verifier
        // has made sure that they stay within the size of the frame that they've declared.
        unsafe { self.data.get_unchecked(index) }
    }

    /// Retrieve the top-most value on the operand stack.
    #[inline(always)]
    pub fn pop(&self) -> Value<'gc> {
        self.stack_pointer.set(self.stack_pointer.get() - 1);

        read(self.entry(self.stack_pointer.get()))
    }

    /// Peek the n-th value from the end of the operand stack.
    #[inline(always)]
    pub fn peek(&self, index: usize) -> Value<'gc> {
        read(self.entry(self.stack_pointer.get() - index - 1))
    }

    #[inline(always)]
    pub fn stack_top(&self) -> &'a Cell<Value<'gc>> {
        self.entry(self.stack_pointer.get() - 1)
    }

    #[inline(always)]
    pub fn value_at(&self, index: usize) -> Value<'gc> {
        read(self.entry(index))
    }

    #[inline(always)]
    pub fn set_value_at(&self, index: usize, value: Value<'gc>) {
        write(self.entry(index), value);
    }

    #[inline(always)]
    pub fn pop_args(&self, arg_count: u32) -> &'a [Cell<Value<'gc>>] {
        let arg_count = arg_count as usize;
        let base = self.stack_pointer.get() - arg_count;

        self.set_stack_pointer(base);

        &self.data[base..base + arg_count]
    }

    /// Like `pop_args`, but leaves them on the operand stack.
    pub fn peek_args(&self, arg_count: u32) -> &'a [Cell<Value<'gc>>] {
        let end = self.stack_pointer.get();

        &self.data[end - arg_count as usize..end]
    }

    /// Get a range of the entries, starting with the locals.
    pub fn values(&self, range: Range<usize>) -> &'a [Cell<Value<'gc>>] {
        &self.data[range]
    }

    #[inline(always)]
    pub fn set_stack_pointer(&self, size: usize) {
        self.stack_pointer.set(size);
    }

    /// Get the number of entries currently on the stack.
    pub fn len(&self) -> usize {
        self.stack_pointer.get()
    }

    /// Move out of this StackFrame, leaving it empty and creating a new StackFrame
    /// that points to the same data as this one.
    pub fn take(&mut self) -> Self {
        let new_frame = Self {
            data: self.data,
            stack_pointer: self.stack_pointer.clone(),
        };

        self.data = &[];
        self.stack_pointer = Cell::new(0);

        new_frame
    }
}
