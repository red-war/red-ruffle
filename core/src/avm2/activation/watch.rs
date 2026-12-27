//! Watching what methods do, to find out whether their results can be kept, see `avm2::memo`

use crate::avm2::Multiname;
use crate::avm2::activation::Activation;
use crate::avm2::class::AllocatorFn;
use crate::avm2::error::Error;
use crate::avm2::function::{FunctionArgs, exec};
use crate::avm2::globals::effects::Effect;
use crate::avm2::memo::{Memo, Part, Readers, Rehearsal, Results, Shortcut, Watcher, is_same};
use crate::avm2::method::{Method, NativeMethodImpl};
use crate::avm2::object::{
    ClassObject, Object, TObject, array_allocator, byte_array_allocator, dictionary_allocator,
    scriptobject_allocator, vector_allocator,
};
use crate::avm2::op::Op;
use crate::avm2::property::Property;
use crate::avm2::scope::ScopeChain;
use crate::avm2::value::Value;
use gc_arena::Gc;
use std::cell::Cell;

/// The number of instructions after which it gets too much to watch a method.
const MAX_STEPS: u32 = 1_000_000;

/// How many rehearsals it takes to believe that a method isn't influenced by random numbers.
const MIN_REHEARSALS: u32 = 32;

/// The largest number that `Math.random` can return.
const LARGEST_RANDOM_NUMBER: f64 = 1.0 - 1.0 / (1u32 << 31) as f64;

/// Why something can't happen during a watch.
type Refusal = &'static str;

impl<'a, 'gc> Activation<'a, 'gc> {
    /// Runs a method that's either being watched, or that there might be a result for.
    #[inline(never)]
    pub fn run_memoized(
        &mut self,
        method: Method<'gc>,
        scope: ScopeChain<'gc>,
        receiver: Value<'gc>,
        bound_superclass: Option<ClassObject<'gc>>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let shortcut = method.trial().shortcut();
        if shortcut != Shortcut::None {
            let result = match shortcut {
                Shortcut::MaybeDecoder(decoder) | Shortcut::Decoder(decoder) => {
                    self.decode(decoder, method, scope, receiver, bound_superclass)
                }
                _ => self.decompress(method, scope, receiver, bound_superclass),
            };
            if let Some(result) = result {
                return result;
            }

            // What it returns isn't of much interest
            if method.trial().shortcut() != Shortcut::None {
                return if self.context.avm2.memos.is_watching() {
                    self.run_watched(method)
                } else {
                    self.run_actions(method)
                };
            }
        }

        let memos = &self.context.avm2.memos;
        if memos.is_checking {
            return self.run_actions(method);
        }

        if memos.is_due(method)
            && let Some(result) = self.recall(method, receiver)
        {
            return result;
        }

        let memos = &self.context.avm2.memos;
        if memos.is_watching() {
            return self.run_watched(method);
        }

        let trial = method.trial();
        if method.bound_class().is_none() || method.is_variadic() || receiver.is_primitive() {
            trial.give_up();
            return self.run_actions(method);
        }

        if !trial.is_over(&memos.settings) {
            let work_before = self.work_done();
            let result = self.run_actions(method);
            trial.note_call(self.work_done() - work_before, &self.context.avm2.memos);
            return result;
        }

        self.run_and_keep(method, scope, receiver, bound_superclass)
    }

    /// Stands for how much has been done so far, by the number of calls and branches.
    fn work_done(&self) -> u64 {
        let context = &self.context;
        context.avm2.work_done(*context.actions_since_timeout_check)
    }

    /// The arguments that this activation's method got. They're only there until it starts.
    pub(super) fn arguments(&self, method: Method<'gc>) -> &'a [Cell<Value<'gc>>] {
        // The receiver comes first
        self.stack.values(1..1 + method.signature().len())
    }

    /// Returns the result that has been kept for this call, if there's one.
    fn recall(
        &mut self,
        method: Method<'gc>,
        receiver: Value<'gc>,
    ) -> Option<Result<Value<'gc>, Error<'gc>>> {
        let memo = method.memo()?;
        let results = memo.results(receiver)?;
        let (value, work) =
            results.find(self.arguments(method), self.context.avm2.memos.period())?;
        let uses = memo.note_use(work);

        let mc = self.gc();
        let memos = &mut self.context.avm2.memos;
        memos.statistics.uses += 1;
        memos.statistics.saved_work += work;

        if let Some(watcher) = &memos.watcher {
            Results::add_user(results, watcher.results, mc);
        } else if uses.is_multiple_of(memos.settings.check_interval) {
            return Some(self.check_result(method, memo, value));
        }

        Some(Ok(value))
    }

    /// Runs a method in spite of there being a result for it, to see whether that's right.
    #[cold]
    fn check_result(
        &mut self,
        method: Method<'gc>,
        memo: Gc<'gc, Memo<'gc>>,
        kept_value: Value<'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        self.context.avm2.memos.is_checking = true;
        let result = self.run_actions(method);
        let memos = &mut self.context.avm2.memos;
        memos.is_checking = false;
        memos.statistics.checks += 1;

        if !matches!(&result, Ok(value) if is_same(*value, kept_value)) {
            memos.statistics.mistakes += 1;
            tracing::error!("Kept {kept_value:?} for {method:?}, but it should be {result:?}");
            method.trial().give_up();
            Memo::drop_all(memo, self.gc());
        }

        result
    }

    /// Watches a method while it runs, and keeps its result if that's possible.
    fn run_and_keep(
        &mut self,
        method: Method<'gc>,
        scope: ScopeChain<'gc>,
        receiver: Value<'gc>,
        bound_superclass: Option<ClassObject<'gc>>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let mc = self.gc();
        let arguments = self.arguments(method).iter().map(Cell::get);
        let arguments = arguments.collect::<Box<[_]>>();
        let memo = self.context.avm2.memos.memo_of(method, mc);
        let results = Memo::results_or_new(memo, receiver, mc);

        let work_before = self.work_done();
        self.start_watch(results, None);
        let result = self.run_watched(method);
        let watcher = self.context.avm2.memos.watcher.take();
        let work = self.work_done() - work_before;

        let (Some(watcher), Ok(value)) = (watcher, &result) else {
            method.trial().put_off(&self.context.avm2.memos);
            return result;
        };
        let value = *value;

        let is_unproven =
            watcher.has_asked_for_random_numbers && memo.rehearsals() < MIN_REHEARSALS;
        let rehearsals: &[Rehearsal] = if is_unproven {
            &[
                Rehearsal::Fixed(0.0),
                Rehearsal::Fixed(LARGEST_RANDOM_NUMBER),
                Rehearsal::Random,
                Rehearsal::Random,
            ]
        } else if !value.is_primitive() {
            // It might be a new object each time
            &[Rehearsal::Random]
        } else {
            &[]
        };

        for rehearsal in rehearsals {
            self.start_watch(results, Some(*rehearsal));
            let args = FunctionArgs::from_slice(&arguments);
            let again = exec(method, scope, receiver, bound_superclass, args, self, None);
            let watcher_again = self.context.avm2.memos.watcher.take();

            let is_the_same = matches!(
                (&again, &watcher_again),
                (Ok(v), Some(w)) if is_same(*v, value) && w.path == watcher.path
            );
            if !is_the_same {
                method.trial().give_up();
                return result;
            }
        }
        if is_unproven {
            memo.note_rehearsals(rehearsals.len() as u32);
        }

        if results.is_valid() && !is_unproven {
            let period = self.context.avm2.memos.period();
            Results::keep(results, arguments, value, work, period, mc);
        }
        if !memo.note_watch(work, 1 + rehearsals.len() as u64) {
            method.trial().put_off(&self.context.avm2.memos);
            Memo::drop_all(memo, mc);
        }

        result
    }

    pub(super) fn start_watch(
        &mut self,
        results: Gc<'gc, Results<'gc>>,
        rehearsal: Option<Rehearsal>,
    ) {
        let memos = &mut self.context.avm2.memos;
        memos.statistics.watches += 1;
        memos.watcher = Some(Watcher {
            results,
            created: Gc::new(self.context.gc_context, Readers::marker()),
            rehearsal,
            has_asked_for_random_numbers: false,
            path: 0,
            steps: 0,
        });
    }

    /// Ends the watch because something that it doesn't allow is about to happen. That's an error
    /// if the method only gets rehearsed, because then it really mustn't happen.
    #[cold]
    pub fn end_watch(&mut self, refusal: Refusal) -> Result<(), Error<'gc>> {
        match self.context.avm2.memos.watcher.take() {
            Some(watcher) if watcher.rehearsal.is_some() => Err(refusal.into()),
            _ => {
                let call_stack = self.avm2().call_stack();
                tracing::debug!("The method {refusal}{}", call_stack.borrow());
                Ok(())
            }
        }
    }

    fn end_watch_if_refused(&mut self, result: Result<(), Refusal>) -> Result<(), Error<'gc>> {
        match result {
            Ok(()) => Ok(()),
            Err(refusal) => self.end_watch(refusal),
        }
    }

    fn run_watched(&mut self, method: Method<'gc>) -> Result<Value<'gc>, Error<'gc>> {
        if let Some(watcher) = &mut self.context.avm2.memos.watcher {
            watcher.note_step(method.as_ptr() as usize);
        }

        self.run_actions_from::<true>(method, 0)
    }

    /// Looks at the instruction that comes next. Returns whether the method is still watched.
    pub fn watch_op(&mut self, ip: usize, op: &Op<'gc>) -> Result<bool, Error<'gc>> {
        let Some(watcher) = &mut self.context.avm2.memos.watcher else {
            return Ok(false);
        };
        watcher.note_step(ip);

        let check = if watcher.steps > MAX_STEPS {
            Err("takes too long")
        } else {
            self.check_op(op)
        };
        self.end_watch_if_refused(check)?;

        Ok(self.context.avm2.memos.is_watching())
    }

    /// Takes note of the objects that instructions have just created.
    pub fn watch_op_result(&mut self, op: &Op<'gc>) {
        if matches!(
            op,
            Op::NewActivation { .. }
                | Op::NewArray { .. }
                | Op::NewFunction { .. }
                | Op::NewObject { .. }
        ) && let Value::Object(object) = self.stack.peek(0)
        {
            self.note_creation(object);
        }
    }

    /// To be called before a native function runs. Returns whether the object that it returns has
    /// to be passed to `note_creation`.
    pub fn watch_native(
        &mut self,
        native_method: NativeMethodImpl,
        receiver: Value<'gc>,
        args: FunctionArgs<'_, 'gc>,
    ) -> Result<bool, Error<'gc>> {
        if !self.context.avm2.memos.is_watching() {
            return Ok(false);
        }

        let check = self.check_native(native_method, receiver, args);
        self.end_watch_if_refused(check)?;

        let effect = self.context.avm2.memos.effect_of(native_method);
        Ok(matches!(
            effect,
            Some(Effect::Copies | Effect::Creates | Effect::SortsReceiver)
        ))
    }

    /// To be called before a class is called like a function, which usually converts a value.
    pub fn watch_conversion(
        &mut self,
        class: ClassObject<'gc>,
        args: FunctionArgs<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        if !self.context.avm2.memos.is_watching() {
            return Ok(());
        }

        let definition = class.inner_class_definition();
        let is_known = definition.is_builtin_numeric()
            || definition.is_builtin_boolean()
            || definition.is_builtin_string();
        if !is_known || args.iter().any(|arg| !arg.is_primitive()) {
            self.end_watch("calls a class")?;
        }
        Ok(())
    }

    /// To be called before an instance of a class gets created.
    pub fn watch_construction(
        &mut self,
        class: ClassObject<'gc>,
        args: FunctionArgs<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        if !self.context.avm2.memos.is_watching() {
            return Ok(());
        }

        let definition = class.inner_class_definition();
        let is_known = if definition.custom_constructor().is_some() {
            definition.is_builtin_numeric()
                || definition.is_builtin_boolean()
                || definition.is_builtin_string()
                || (definition == self.avm2().class_defs().object && args.is_empty())
        } else {
            let allocator = definition.instance_allocator().0;
            [
                scriptobject_allocator as AllocatorFn,
                array_allocator,
                byte_array_allocator,
                dictionary_allocator,
                vector_allocator,
            ]
            .iter()
            .any(|known| std::ptr::fn_addr_eq(*known, allocator))
        };

        if !is_known {
            self.end_watch("creates a special object")?;
        }
        Ok(())
    }

    /// Takes note of an object that nobody has got to know yet.
    pub fn note_creation(&mut self, object: Object<'gc>) {
        if let Some(watcher) = &self.context.avm2.memos.watcher {
            object.base().set_readers(watcher.created, self.gc());
        }
    }

    fn is_created(&self, object: Object<'gc>) -> bool {
        let created = self.context.avm2.memos.watcher.as_ref().map(|w| w.created);
        match (object.base().readers(), created) {
            (Some(readers), Some(created)) => Gc::ptr_eq(readers, created),
            _ => false,
        }
    }

    /// Lets an object know that the method's result relies on the given part of it.
    fn note_read(&mut self, object: Object<'gc>, part: Part) {
        let Some(watcher) = &self.context.avm2.memos.watcher else {
            return;
        };

        let is_created = |readers: Gc<'gc, Readers<'gc>>| Gc::ptr_eq(readers, watcher.created);
        if !object.base().readers().is_some_and(is_created) {
            Readers::let_know(object, part, watcher.results, self.context.gc_context);
        }
    }

    /// Takes note of the method looking for something in an object that isn't one of its slots.
    /// What isn't there is then looked for in its prototypes.
    fn note_contents_read(&mut self, object: Object<'gc>) -> Result<(), Refusal> {
        let mut next = Some(object);
        while let Some(object) = next {
            self.note_own_contents_read(object)?;
            next = object.proto();
        }

        Ok(())
    }

    fn note_own_contents_read(&mut self, object: Object<'gc>) -> Result<(), Refusal> {
        match object {
            Object::ArrayObject(_)
            | Object::ClassObject(_)
            | Object::DictionaryObject(_)
            | Object::FunctionObject(_)
            | Object::ScriptObject(_)
            | Object::VectorObject(_) => {
                self.note_read(object, Part::CONTENTS);
                Ok(())
            }

            // Nobody gets to know when one of these changes
            Object::ByteArrayObject(_) if self.is_created(object) => Ok(()),
            _ => Err("reads from a special object"),
        }
    }

    fn note_property_read(
        &mut self,
        value: Value<'gc>,
        name: &Multiname<'gc>,
        is_call: bool,
    ) -> Result<(), Refusal> {
        if matches!(value, Value::Null | Value::Undefined) {
            return Err("reads from null");
        }

        match (value.vtable(self).get_trait(name), value) {
            (
                Some(Property::Slot { slot_id } | Property::ConstSlot { slot_id }),
                Value::Object(object),
            ) => {
                self.note_read(object, Part::slot(slot_id));
                Ok(())
            }
            // Methods are looked at when they are called
            (Some(Property::Virtual { get: Some(_), .. }), _) => Ok(()),
            (Some(Property::Method { .. }), _) if is_call => Ok(()),
            // Binding it always leads to the same function. That's not what happens for XML objects
            (Some(Property::Method { .. }), Value::Object(object))
                if object.as_xml_object().is_none() && object.as_xml_list_object().is_none() =>
            {
                Ok(())
            }
            (Some(_), _) => Err("binds a method, or reads what can't be read"),
            (None, Value::Object(object)) => self.note_contents_read(object),
            (None, _) => match value.proto(self) {
                Some(proto) => self.note_contents_read(proto),
                None => Ok(()),
            },
        }
    }

    fn check_property_write(
        &mut self,
        value: Value<'gc>,
        name: &Multiname<'gc>,
    ) -> Result<(), Refusal> {
        let Value::Object(object) = value else {
            return Err("writes to something that isn't an object");
        };

        match object.vtable().get_trait(name) {
            // The setter is looked at when it's called
            Some(Property::Virtual { set: Some(_), .. }) => Ok(()),
            _ if self.is_created(object) => Ok(()),
            _ => Err("writes to an object"),
        }
    }

    /// Finds out which object an instruction is about, if there are `index` other values on top of
    /// it on the stack. Those start with what the name is made of, if it's only known at runtime.
    fn object_and_name(
        &mut self,
        name: &Gc<'gc, Multiname<'gc>>,
        index: usize,
    ) -> Result<(Value<'gc>, RuntimeName<'gc>), Refusal> {
        if name.has_lazy_ns() {
            return Err("uses a namespace that's only known at runtime");
        }
        if !name.has_lazy_name() {
            let name = Multiname::clone(name);
            return Ok((self.stack.peek(index), RuntimeName::Name(name)));
        }

        let object = self.stack.peek(index + 1);
        match self.stack.peek(index) {
            // Neither indices nor the keys of a dictionary can be names of traits
            Value::Integer(_) | Value::Number(_) => Ok((object, RuntimeName::Key)),
            Value::Object(_) if matches!(object, Value::Object(Object::DictionaryObject(_))) => {
                Ok((object, RuntimeName::Key))
            }
            Value::Object(_) => Err("uses an object as a name"),
            key => match key.coerce_to_string(self) {
                Ok(key) => Ok((object, RuntimeName::Name(name.with_local_name(key)))),
                Err(_) => Err("uses something as a name that can't be one"),
            },
        }
    }

    fn check_get_property(
        &mut self,
        name: &Gc<'gc, Multiname<'gc>>,
        index: usize,
        is_call: bool,
    ) -> Result<(), Refusal> {
        match self.object_and_name(name, index)? {
            (value, RuntimeName::Name(name)) => self.note_property_read(value, &name, is_call),
            (Value::Object(object), RuntimeName::Key) => self.note_contents_read(object),
            (_, RuntimeName::Key) => Err("looks for an index in something that isn't an object"),
        }
    }

    fn check_set_property(
        &mut self,
        name: &Gc<'gc, Multiname<'gc>>,
        index: usize,
    ) -> Result<(), Refusal> {
        match self.object_and_name(name, index)? {
            (value, RuntimeName::Name(name)) => self.check_property_write(value, &name),
            (Value::Object(object), RuntimeName::Key) if self.is_created(object) => Ok(()),
            (_, RuntimeName::Key) => Err("writes to an object"),
        }
    }

    fn check_native(
        &mut self,
        native_method: NativeMethodImpl,
        receiver: Value<'gc>,
        args: FunctionArgs<'_, 'gc>,
    ) -> Result<(), Refusal> {
        // XML objects have their own idea of being equal
        let is_xml = |value: Value<'gc>| {
            matches!(
                value,
                Value::Object(Object::XmlObject(_) | Object::XmlListObject(_))
            )
        };

        match self.context.avm2.memos.effect_of(native_method) {
            Some(Effect::Nothing | Effect::Random | Effect::Creates) => {
                if args.iter().all(|arg| arg.is_primitive()) {
                    Ok(())
                } else {
                    Err("gives an object to a native function")
                }
            }
            Some(Effect::ReadsReceiver | Effect::ReadsOnlyReceiver) if args.iter().any(is_xml) => {
                Err("compares XML")
            }
            Some(Effect::ReadsReceiver) => match receiver {
                Value::Object(object) => self.note_contents_read(object),
                _ => Ok(()),
            },
            Some(Effect::ReadsOnlyReceiver) => match receiver {
                Value::Object(object) => self.note_own_contents_read(object),
                _ => Ok(()),
            },
            Some(Effect::Copies) => {
                for value in std::iter::once(receiver).chain(args) {
                    if let Value::Object(object) = value {
                        self.note_contents_read(object)?;
                    }
                }
                Ok(())
            }
            Some(Effect::ChangesReceiver) => match receiver {
                Value::Object(object) if self.is_created(object) => Ok(()),
                _ => Err("has a native function use an object that can change"),
            },
            Some(Effect::SortsReceiver) => self.check_sorting(receiver, args),
            None => Err("calls a native function"),
        }
    }

    /// Takes note of what is going to be read to compare the elements of an array. If that takes a
    /// function or a getter, it's looked at when it's called.
    fn check_sorting(
        &mut self,
        receiver: Value<'gc>,
        args: FunctionArgs<'_, 'gc>,
    ) -> Result<(), Refusal> {
        let elements_of = |value: Value<'gc>| match value {
            Value::Object(object @ Object::ArrayObject(_)) => {
                let array = object.as_array_storage()?;
                let elements = array.iter().collect::<Option<Vec<_>>>()?;
                Some((object, elements))
            }
            _ => None,
        };

        let Some((array, elements)) = elements_of(receiver) else {
            return Err("sorts something that isn't an array, or has holes");
        };
        if !self.is_created(array) {
            return Err("sorts an array that can change");
        }
        self.note_contents_read(array)?;

        let mut names = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let values = match elements_of(arg) {
                Some((array, elements)) => {
                    self.note_contents_read(array)?;
                    if i == 0 && !elements.iter().all(|e| matches!(e, Value::String(_))) {
                        return Err("sorts by something that isn't a name");
                    }
                    elements
                }
                None => vec![arg],
            };
            if i == 0 {
                names = values;
            }
        }

        let namespace = self.avm2().find_public_namespace();
        for name in names {
            match name {
                Value::String(name) => {
                    let name = Multiname::new(namespace, name);
                    for element in &elements {
                        self.note_property_read(*element, &name, false)?;
                    }
                }
                Value::Object(Object::FunctionObject(_)) => {}
                Value::Object(_) => return Err("sorts by something that isn't a name"),
                // These are options
                _ => {}
            }
        }
        Ok(())
    }

    /// Checks whether an instruction does nothing other than reading things, creating objects, or
    /// changing objects that have just been created. Takes note of what it's going to read.
    fn check_op(&mut self, op: &Op<'gc>) -> Result<(), Refusal> {
        let is_special_when_compared = |value: Value<'gc>| {
            matches!(
                value,
                Value::Object(
                    Object::NamespaceObject(_)
                        | Object::QNameObject(_)
                        | Object::XmlObject(_)
                        | Object::XmlListObject(_)
                )
            )
        };

        match op {
            // These only concern the method's own stack, registers and scopes, along with things
            // that never change, like the type of an object. Wherever objects would have to be
            // converted to primitive values, `Value::coerce_to_primitive` ends the watch.
            Op::AddI
            | Op::ApplyType { .. }
            | Op::AsType { .. }
            | Op::AsTypeLate
            | Op::BitAnd
            | Op::BitNot
            | Op::BitOr
            | Op::BitXor
            | Op::Coerce { .. }
            | Op::CoerceSwapPop { .. }
            | Op::CoerceA
            | Op::CoerceB
            | Op::CoerceD
            | Op::CoerceDSwapPop
            | Op::CoerceI
            | Op::CoerceISwapPop
            | Op::CoerceO
            | Op::CoerceS
            | Op::CoerceU
            | Op::CoerceUSwapPop
            | Op::ConvertO
            | Op::ConvertS
            | Op::Debug { .. }
            | Op::DebugFile { .. }
            | Op::DebugLine { .. }
            | Op::DecLocal { .. }
            | Op::DecLocalI { .. }
            | Op::Decrement
            | Op::DecrementI
            | Op::Divide
            | Op::Dup
            | Op::GetLocal { .. }
            | Op::GetSlotOfLocal { .. }
            | Op::GetOuterScope { .. }
            | Op::GetScopeObject { .. }
            | Op::GreaterEquals
            | Op::GreaterThan
            | Op::IfFalse { .. }
            | Op::IfTrue { .. }
            | Op::IncLocal { .. }
            | Op::IncLocalI { .. }
            | Op::Increment
            | Op::IncrementI
            | Op::IsType { .. }
            | Op::IsTypeLate
            | Op::Jump { .. }
            | Op::Kill { .. }
            | Op::LessEquals
            | Op::LessThan
            | Op::LookupSwitch(_)
            | Op::LShift
            | Op::Modulo
            | Op::Multiply
            | Op::MultiplyI
            | Op::Negate
            | Op::NegateI
            | Op::NewActivation { .. }
            | Op::NewArray { .. }
            | Op::NewFunction { .. }
            | Op::NewObject { .. }
            | Op::Nop
            | Op::Not
            | Op::Pop
            | Op::PopJump { .. }
            | Op::PopScope
            | Op::PushDouble { .. }
            | Op::PushFalse
            | Op::PushInt { .. }
            | Op::PushNull
            | Op::PushScope { .. }
            | Op::PushString { .. }
            | Op::PushTrue
            | Op::PushUint { .. }
            | Op::PushUndefined
            | Op::ReturnValue { .. }
            | Op::ReturnVoid { .. }
            | Op::RShift
            | Op::SetLocal { .. }
            | Op::StoreLocal { .. }
            | Op::Subtract { .. }
            | Op::SubtractI
            | Op::Swap
            | Op::Sxi1
            | Op::Sxi16
            | Op::Sxi8
            | Op::TypeOf
            | Op::URShift => Ok(()),

            Op::Add { .. } | Op::Equals | Op::StrictEquals => {
                if is_special_when_compared(self.stack.peek(0))
                    || is_special_when_compared(self.stack.peek(1))
                {
                    Err("compares or adds XML")
                } else {
                    Ok(())
                }
            }

            // Whatever is called is looked at by itself
            Op::Call { .. }
            | Op::CallMethod { .. }
            | Op::CallStatic { .. }
            | Op::Construct { .. }
            | Op::ConstructSuper { .. } => Ok(()),
            Op::CallNative {
                method, num_args, ..
            } => {
                let receiver = self.stack.peek(*num_args as usize);
                let args = FunctionArgs::from_cell_slice(self.stack.peek_args(*num_args));
                self.check_native(*method, receiver, args)
            }
            Op::CallProperty {
                multiname,
                num_args,
            }
            | Op::CallPropLex {
                multiname,
                num_args,
            }
            | Op::CallPropVoid {
                multiname,
                num_args,
            }
            | Op::ConstructProp {
                multiname,
                num_args,
            } => self.check_get_property(multiname, *num_args as usize, true),
            Op::ConstructSlot { index, num_args } => {
                self.check_get_slot(*index, *num_args as usize)
            }

            Op::GetPropertyStatic { multiname }
            | Op::GetPropertyFast { multiname }
            | Op::GetPropertySlow { multiname } => self.check_get_property(multiname, 0, false),
            Op::GetSlot { index } => self.check_get_slot(*index, 0),
            Op::GetScriptGlobals { script } | Op::GetSlotOfGlobals { script, .. }
                if script.is_initialized() =>
            {
                Ok(())
            }
            Op::FindDef { multiname } => match self.domain().get_defining_script(multiname) {
                Some((_, script)) if script.is_initialized() => Ok(()),
                _ => Err("initializes a script"),
            },
            Op::HasNext | Op::NextName | Op::NextValue => {
                self.check_enumeration(self.stack.peek(1))
            }
            Op::HasNext2 {
                object_register, ..
            } => {
                let value = self.stack.value_at(*object_register as usize);
                self.check_enumeration(value)
            }
            Op::HasNext2Where { search } => {
                let value = self.stack.value_at(search.object_register as usize);
                self.check_enumeration(value)
            }
            Op::HasNext2Unless { in_loop } => {
                let value = self.stack.value_at(in_loop.object_register as usize);
                self.check_enumeration(value)
            }
            Op::In => self.check_enumeration(self.stack.peek(0)),

            Op::DeleteProperty { multiname } => self.check_set_property(multiname, 0),
            Op::InitProperty { multiname }
            | Op::SetPropertyStatic { multiname }
            | Op::SetPropertyFast { multiname }
            | Op::SetPropertySlow { multiname } => self.check_set_property(multiname, 1),
            Op::SetSlot { .. } | Op::SetSlotCoerceI { .. } | Op::SetSlotNoCoerce { .. } => {
                match self.stack.peek(1) {
                    Value::Object(object) if self.is_created(object) => Ok(()),
                    _ => Err("writes to an object"),
                }
            }

            Op::GetScriptGlobals { .. } | Op::GetSlotOfGlobals { .. } => {
                Err("initializes a script")
            }
            Op::Bkpt
            | Op::BkptLine { .. }
            | Op::CallSuper { .. }
            | Op::CheckFilter
            | Op::Dxns { .. }
            | Op::DxnsLate
            | Op::EscXAttr
            | Op::EscXElem
            | Op::FindProperty { .. }
            | Op::FindPropStrict { .. }
            | Op::GetDescendants { .. }
            | Op::GetSuper { .. }
            | Op::InstanceOf
            | Op::Lf32
            | Op::Lf64
            | Op::Li16
            | Op::Li32
            | Op::Li8
            | Op::NewCatch { .. }
            | Op::NewClass { .. }
            | Op::PushNamespace { .. }
            | Op::PushWith
            | Op::SetGlobalSlot { .. }
            | Op::SetSuper { .. }
            | Op::Sf32
            | Op::Sf64
            | Op::Si16
            | Op::Si32
            | Op::Si8
            | Op::Throw
            | Op::Timestamp => Err("uses an instruction that isn't allowed"),
        }
    }

    fn check_get_slot(&mut self, slot: usize, index: usize) -> Result<(), Refusal> {
        match self.stack.peek(index) {
            Value::Object(object) => {
                self.note_read(object, Part::slot(slot));
                Ok(())
            }
            _ => Err("reads from null"),
        }
    }

    fn check_enumeration(&mut self, value: Value<'gc>) -> Result<(), Refusal> {
        match value {
            Value::Object(object) => self.note_contents_read(object),
            Value::Null | Value::Undefined => Ok(()),
            _ => Err("enumerates a primitive value"),
        }
    }
}

enum RuntimeName<'gc> {
    Name(Multiname<'gc>),

    /// An index or a key of a dictionary, which can't be the name of a trait.
    Key,
}
