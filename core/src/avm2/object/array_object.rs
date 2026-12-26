//! Array-structured objects

use crate::avm2::activation::Activation;
use crate::avm2::array::ArrayStorage;
use crate::avm2::error::Error;
use crate::avm2::function::BoundMethod;
use crate::avm2::index::ArrayIndex;
use crate::avm2::memo::{Part, is_same};
use crate::avm2::multiname::Multiname;
use crate::avm2::object::script_object::ScriptObjectData;
use crate::avm2::object::{ClassObject, FunctionObject, Object, TObject};
use crate::avm2::value::Value;
use crate::context::UpdateContext;
use crate::string::AvmString;
use core::fmt;
use gc_arena::barrier::unlock;
use gc_arena::lock::{Lock, RefLock};
use gc_arena::{Collect, Gc, GcWeak, Mutation};
use ruffle_common::utils::HasPrefixField;
use ruffle_macros::istr;
use std::cell::{Ref, RefMut};

/// A class instance allocator that allocates array objects.
#[inline(never)] // Has it have a single address, see `Activation::watch_construction`
pub fn array_allocator<'gc>(
    class: ClassObject<'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Result<Object<'gc>, Error<'gc>> {
    let base = ScriptObjectData::new(class);

    Ok(ArrayObject(Gc::new(
        activation.gc(),
        ArrayObjectData {
            base,
            array: RefLock::new(ArrayStorage::new(0)),
            callee: Lock::new(None),
        },
    ))
    .into())
}

/// An Object which stores numerical properties in an array.
#[derive(Collect, Clone, Copy)]
#[collect(no_drop)]
pub struct ArrayObject<'gc>(pub Gc<'gc, ArrayObjectData<'gc>>);

#[derive(Collect, Clone, Copy, Debug)]
#[collect(no_drop)]
pub struct ArrayObjectWeak<'gc>(pub GcWeak<'gc, ArrayObjectData<'gc>>);

impl fmt::Debug for ArrayObject<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArrayObject")
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

#[derive(Collect, Clone, HasPrefixField)]
#[collect(no_drop)]
#[repr(C, align(8))]
pub struct ArrayObjectData<'gc> {
    /// Base script object
    base: ScriptObjectData<'gc>,

    /// Array-structured properties
    array: RefLock<ArrayStorage<'gc>>,

    /// What to make the property `callee` of. Hardly any script uses it, but there can be a lot of
    /// calls of methods that have `arguments`.
    callee: Lock<Option<Gc<'gc, BoundMethod<'gc>>>>,
}

impl<'gc> ArrayObject<'gc> {
    /// Construct an empty array.
    pub fn empty(context: &mut UpdateContext<'gc>) -> ArrayObject<'gc> {
        Self::from_storage(context, ArrayStorage::new(0))
    }

    /// Build an array object from storage.
    ///
    /// This will produce an instance of the system `Array` class.
    pub fn from_storage(
        context: &mut UpdateContext<'gc>,
        array: ArrayStorage<'gc>,
    ) -> ArrayObject<'gc> {
        let class = context.avm2.classes().array;
        let base = ScriptObjectData::new(class);

        ArrayObject(Gc::new(
            context.gc(),
            ArrayObjectData {
                base,
                array: RefLock::new(array),
                callee: Lock::new(None),
            },
        ))
    }

    /// Has the property `callee` stand for this method, bound to its receiver.
    pub fn set_callee(self, callee: BoundMethod<'gc>, mc: &Mutation<'gc>) {
        let callee = Some(Gc::new(mc, callee));
        unlock!(Gc::write(mc, self.0), ArrayObjectData, callee).set(callee);
    }

    /// Has to be called before anything is done with properties that aren't elements.
    pub fn make_callee(self, context: &mut UpdateContext<'gc>) {
        let mc = context.gc();
        let callee = unlock!(Gc::write(mc, self.0), ArrayObjectData, callee).take();
        if let Some(callee) = callee {
            let function = FunctionObject::from_bound_method(context, BoundMethod::clone(&callee));
            let name = istr!(context, "callee");
            self.set_dynamic_property(name, function.into(), mc);
            self.set_local_property_is_enumerable(mc, name, false);
        }
    }

    pub fn for_prototype(
        context: &mut UpdateContext<'gc>,
        array_class: ClassObject<'gc>,
    ) -> Object<'gc> {
        let object_class = context.avm2.classes().object;
        let base = ScriptObjectData::custom_new(
            array_class.inner_class_definition(),
            Some(object_class.prototype()),
            array_class.instance_vtable(),
        );

        ArrayObject(Gc::new(
            context.gc(),
            ArrayObjectData {
                base,
                array: RefLock::new(ArrayStorage::new(0)),
                callee: Lock::new(None),
            },
        ))
        .into()
    }

    pub fn set_element(self, mc: &Mutation<'gc>, index: ArrayIndex, value: Value<'gc>) {
        let index = index.as_usize();

        // Not even kept results have to know about it if nothing changes
        if self.base().readers().is_some()
            && let Some(old_value) = self.storage().get(index)
            && is_same(old_value, value)
        {
            return;
        }

        self.storage_mut(mc).set(index, value);
    }

    pub fn storage(self) -> Ref<'gc, ArrayStorage<'gc>> {
        Gc::as_ref(self.0).array.borrow()
    }

    pub fn storage_mut(self, mc: &Mutation<'gc>) -> RefMut<'gc, ArrayStorage<'gc>> {
        self.base().note_change(Part::CONTENTS, mc);
        unlock!(Gc::write(mc, self.0), ArrayObjectData, array).borrow_mut()
    }
}

impl<'gc> TObject<'gc> for ArrayObject<'gc> {
    fn gc_base(&self) -> Gc<'gc, ScriptObjectData<'gc>> {
        HasPrefixField::as_prefix_gc(self.0)
    }

    fn get_property_local(
        self,
        name: &Multiname<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        if name.valid_dynamic_name()
            && let Some(name) = name.local_name()
            && let Some(index) = ArrayIndex::from_wstr(&name)
            && let Some(result) = self.get_index_property(index)
        {
            return Ok(result);
        }

        self.make_callee(activation.context);
        self.base().get_property_local(name, activation)
    }

    fn get_index_property(self, index: ArrayIndex) -> Option<Value<'gc>> {
        let index = index.as_usize();
        self.0.array.borrow().get(index)
    }

    fn set_index_property(
        self,
        activation: &mut Activation<'_, 'gc>,
        index: ArrayIndex,
        value: Value<'gc>,
    ) -> Option<Result<(), Error<'gc>>> {
        self.set_element(activation.gc(), index, value);

        Some(Ok(()))
    }

    fn set_property_local(
        self,
        name: &Multiname<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        let mc = activation.gc();

        if name.valid_dynamic_name()
            && let Some(name) = name.local_name()
            && let Some(index) = ArrayIndex::from_wstr(&name)
        {
            self.set_element(mc, index, value);

            return Ok(());
        }

        self.make_callee(activation.context);
        self.base().set_property_local(name, value, activation)
    }

    fn delete_property_local(
        self,
        activation: &mut Activation<'_, 'gc>,
        name: &Multiname<'gc>,
    ) -> Result<bool, Error<'gc>> {
        let mc = activation.gc();

        if name.valid_dynamic_name()
            && let Some(name) = name.local_name()
            && let Some(index) = ArrayIndex::from_wstr(&name)
        {
            let index = index.as_usize();

            self.storage_mut(mc).delete(index);

            return Ok(true);
        }

        self.make_callee(activation.context);
        Ok(self.base().delete_property_local(mc, name))
    }

    fn has_own_property(self, name: &Multiname<'gc>) -> bool {
        if name.valid_dynamic_name()
            && let Some(name) = name.local_name()
            && let Some(index) = ArrayIndex::from_wstr(&name)
        {
            let index = index.as_usize();

            return self.0.array.borrow().get(index).is_some();
        }

        self.base().has_own_property(name)
            || self.0.callee.get().is_some()
                && name.valid_dynamic_name()
                && name.local_name().is_some_and(|name| &name == b"callee")
    }

    fn get_next_enumerant(
        self,
        mut last_index: u32,
        _activation: &mut Activation<'_, 'gc>,
    ) -> Result<u32, Error<'gc>> {
        let array = self.0.array.borrow();

        let array_length = array.length() as u32;

        // Array enumeration skips over holes.
        if let Some(index) = array.get_next_enumerant(last_index as usize) {
            return Ok(index as u32);
        }

        last_index = std::cmp::max(last_index, array_length);

        drop(array);

        // After enumerating all of the 'normal' array entries,
        // we enumerate all of the local properties stored on the
        // ScriptObject.
        let index = self.base().get_next_enumerant(last_index - array_length);
        if index != 0 {
            return Ok(index + array_length);
        }

        Ok(0)
    }

    fn get_enumerant_name(
        self,
        index: u32,
        _activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let arr_len = self.0.array.borrow().length() as u32;
        if arr_len >= index {
            Ok(index
                .checked_sub(1)
                .map(|index| index.into())
                .unwrap_or(Value::Null))
        } else {
            Ok(self
                .base()
                .get_enumerant_name(index - arr_len)
                .unwrap_or(Value::Null))
        }
    }

    fn property_is_enumerable(&self, name: AvmString<'gc>) -> bool {
        ArrayIndex::from_wstr(&name)
            .is_some_and(|index| index.as_usize() < self.0.array.borrow().length())
            || self.base().property_is_enumerable(name)
    }
}
