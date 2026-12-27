//! Default AVM2 object impl

use crate::avm2::activation::Activation;
use crate::avm2::class::Class;
use crate::avm2::dynamic_map::{DynamicKey, DynamicMap};
use crate::avm2::error;
use crate::avm2::index::{ArrayIndex, parse_u32_index};
use crate::avm2::memo::{Part, Readers, is_same};
use crate::avm2::method::Method;
use crate::avm2::object::{ClassObject, FunctionObject, Object, TObject};
use crate::avm2::value::Value;
use crate::avm2::vtable::VTable;
use crate::avm2::{Error, Multiname, QName};
use crate::context::UpdateContext;
use crate::string::AvmString;
use gc_arena::barrier::{field, unlock};
use gc_arena::{
    Collect, DynamicRoot, Gc, GcWeak, Mutation, Rootable,
    lock::{Lock, RefLock},
};
use std::cell::{Ref, RefMut};
use std::fmt::Debug;

/// A class instance allocator that allocates `ScriptObject`s.
#[inline(never)] // Has it have a single address, see `Activation::watch_construction`
pub fn scriptobject_allocator<'gc>(
    class: ClassObject<'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Result<Object<'gc>, Error<'gc>> {
    let base = ScriptObjectData::new(class);

    Ok(ScriptObject(Gc::new(activation.gc(), base)).into())
}

/// Default implementation of `avm2::Object`.
#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct ScriptObject<'gc>(pub Gc<'gc, ScriptObjectData<'gc>>);

#[derive(Clone, Collect, Copy, Debug)]
#[collect(no_drop)]
pub struct ScriptObjectWeak<'gc>(pub GcWeak<'gc, ScriptObjectData<'gc>>);

#[derive(Clone)]
pub struct ScriptObjectHandle(DynamicRoot<Rootable![ScriptObjectData<'_>]>);

impl ScriptObjectHandle {
    pub fn stash<'gc>(context: &UpdateContext<'gc>, this: ScriptObject<'gc>) -> Self {
        Self(context.dynamic_root.stash(context.gc(), this.0))
    }

    pub fn fetch<'gc>(&self, context: &UpdateContext<'gc>) -> ScriptObject<'gc> {
        ScriptObject(context.dynamic_root.fetch(&self.0))
    }
}

/// Base data common to all `TObject` implementations.
///
/// Host implementations of `TObject` should embed `ScriptObjectData` and
/// forward any trait method implementations it does not overwrite to this
/// struct.
#[derive(Clone, Collect)]
#[collect(no_drop)]
#[repr(align(8))]
pub struct ScriptObjectData<'gc> {
    /// Values stored on this object.
    values: RefLock<DynamicMap<DynamicKey<'gc>, Value<'gc>>>,

    /// Slots stored on this object.
    slots: Box<[Lock<Value<'gc>>]>,

    /// Implicit prototype of this script object.
    proto: Lock<Option<Object<'gc>>>,

    /// The `Class` that this is an instance of.
    instance_class: Class<'gc>,

    /// The table used for non-dynamic property lookups.
    vtable: Lock<VTable<'gc>>,

    /// The first in a linked list of the methods bound to this object.
    bound_methods: Lock<Option<FunctionObject<'gc>>>,

    /// The kept results that rely on what's in this object, which have to know about any changes.
    readers: Lock<Option<Gc<'gc, Readers<'gc>>>>,
}

impl<'gc> TObject<'gc> for ScriptObject<'gc> {
    fn gc_base(&self) -> Gc<'gc, ScriptObjectData<'gc>> {
        self.0
    }

    fn get_index_property(self, index: ArrayIndex) -> Option<Value<'gc>> {
        self.base().get_dynamic_index(index)
    }

    fn set_index_property(
        self,
        activation: &mut Activation<'_, 'gc>,
        index: ArrayIndex,
        value: Value<'gc>,
    ) -> Option<Result<(), Error<'gc>>> {
        self.base()
            .set_dynamic_index(index, value, activation.gc())
            .then_some(Ok(()))
    }
}

/// Due to a quirk in avmplus, only values that fit in 28 bits are considered
/// to be integers. Other values remain strings.
const MAX_U28: u32 = 2u32.pow(28) - 1;

pub fn maybe_int_property(name: AvmString<'_>) -> DynamicKey<'_> {
    if let Some(val) = parse_u32_index(&name, MAX_U28) {
        DynamicKey::Uint(val)
    } else {
        DynamicKey::String(name)
    }
}

impl<'gc> ScriptObject<'gc> {
    /// Creates an instance of the Object class, exactly as if `new Object()`
    /// were called, but without going through any construction or call
    /// machinery (since it's unnecessary for the Object class).
    pub fn new_object(context: &mut UpdateContext<'gc>) -> Object<'gc> {
        let object_class = context.avm2.classes().object;

        ScriptObject(Gc::new(context.gc(), ScriptObjectData::new(object_class))).into()
    }

    /// Creates another instance of the same class with the same properties.
    pub fn copy(self, mc: &Mutation<'gc>) -> Self {
        let mut data = ScriptObjectData::clone(&self.0);
        data.bound_methods = Lock::new(None);
        data.readers = Lock::new(None);
        Self(Gc::new(mc, data))
    }

    /// Construct an instance with a possibly-none class and proto chain.
    /// NOTE: this is a low-level function.
    /// This should *not* be used unless you really need
    /// to do something low-level, weird or lazily initialize the object.
    /// You shouldn't let scripts observe this weirdness.
    ///
    /// The proper way to create a normal empty ScriptObject (AS "Object") is to call
    /// `ScriptObject::new_object(activation.context)`.
    ///
    /// Calling `custom_object(mc, object_class, object_class.prototype()` is
    /// technically also equivalent, but not recommended outside VM initialization code
    pub fn custom_object(
        mc: &Mutation<'gc>,
        class: Class<'gc>,
        proto: Option<Object<'gc>>,
        vtable: VTable<'gc>,
    ) -> Object<'gc> {
        ScriptObject(Gc::new(
            mc,
            ScriptObjectData::custom_new(class, proto, vtable),
        ))
        .into()
    }
}

impl<'gc> ScriptObjectData<'gc> {
    /// Create new object data of a given class.
    /// This is a low-level function used to implement things like object allocators.
    pub fn new(instance_of: ClassObject<'gc>) -> Self {
        Self::custom_new(
            instance_of.inner_class_definition(),
            Some(instance_of.prototype()),
            instance_of.instance_vtable(),
        )
    }

    /// Create new custom object data of a given possibly-none class and prototype.
    /// This is a low-level function used to implement things like object allocators.
    /// This should *not* be used, unless you really need
    /// to do something weird or lazily initialize the object.
    /// You shouldn't let scripts observe this weirdness.
    pub fn custom_new(
        instance_class: Class<'gc>,
        proto: Option<Object<'gc>>,
        vtable: VTable<'gc>,
    ) -> Self {
        let slot_table = vtable.slot_table();

        // We use `iter` and `collect` rather than setting elements of a Box<[]>
        // or pushing to a Vec for better performance
        let slots = slot_table
            .iter()
            .map(|slot_info| Lock::new(slot_info.default_value))
            .collect::<Box<_>>();

        ScriptObjectData {
            values: RefLock::new(Default::default()),
            slots,
            proto: Lock::new(proto),
            instance_class,
            vtable: Lock::new(vtable),
            bound_methods: Lock::new(None),
            readers: Lock::new(None),
        }
    }
}

#[derive(Clone, Copy)]
pub struct ScriptObjectWrapper<'gc>(pub Gc<'gc, ScriptObjectData<'gc>>);

impl<'gc> ScriptObjectWrapper<'gc> {
    /// The function object for the given method of this object, if there has been one before.
    pub fn bound_method(self, method: Method<'gc>) -> Option<FunctionObject<'gc>> {
        std::iter::successors(self.0.bound_methods.get(), |f| f.next_bound_method())
            .find(|f| f.executable().as_method() == method)
    }

    pub fn add_bound_method(self, mc: &Mutation<'gc>, function: FunctionObject<'gc>) {
        function.set_next_bound_method(self.0.bound_methods.get(), mc);
        unlock!(Gc::write(mc, self.0), ScriptObjectData, bound_methods).set(Some(function));
    }

    pub fn readers(self) -> Option<Gc<'gc, Readers<'gc>>> {
        self.0.readers.get()
    }

    pub fn set_readers(self, readers: Gc<'gc, Readers<'gc>>, mc: &Mutation<'gc>) {
        unlock!(Gc::write(mc, self.0), ScriptObjectData, readers).set(Some(readers));
    }

    /// To be called before the given part of this object changes.
    #[inline(always)]
    pub fn note_change(self, part: Part, mc: &Mutation<'gc>) {
        if let Some(readers) = self.readers() {
            Readers::note_change(readers, part, mc);
        }
    }

    /// Retrieve the values stored directly on this ScriptObjectData.
    pub fn values(&self) -> Ref<'_, DynamicMap<DynamicKey<'gc>, Value<'gc>>> {
        self.0.values.borrow()
    }

    pub fn values_mut(
        &self,
        mc: &Mutation<'gc>,
    ) -> RefMut<'_, DynamicMap<DynamicKey<'gc>, Value<'gc>>> {
        self.note_change(Part::CONTENTS, mc);
        unlock!(Gc::write(mc, self.0), ScriptObjectData, values).borrow_mut()
    }

    pub fn get_property_local(
        self,
        multiname: &Multiname<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let dynamic_lookup = get_dynamic_property(
            activation,
            multiname,
            Some(&*self.values()),
            self.proto(),
            self.instance_class(),
        )?;

        if let Some(value) = dynamic_lookup {
            Ok(value)
        } else {
            // Special case: Unresolvable properties on dynamic classes are treated
            // as dynamic properties that have not yet been set, and yield
            // `undefined`
            if self.is_sealed() {
                Err(error::make_reference_error(
                    activation,
                    error::ReferenceErrorCode::InvalidRead,
                    multiname,
                    self.instance_class(),
                ))
            } else {
                Ok(Value::Undefined)
            }
        }
    }

    pub fn set_property_local(
        self,
        multiname: &Multiname<'gc>,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        if self.is_sealed() || !multiname.valid_dynamic_name() {
            return Err(error::make_reference_error(
                activation,
                error::ReferenceErrorCode::InvalidWrite,
                multiname,
                self.instance_class(),
            ));
        }

        let Some(local_name) = multiname.local_name() else {
            return Err(error::make_reference_error(
                activation,
                error::ReferenceErrorCode::InvalidWrite,
                multiname,
                self.instance_class(),
            ));
        };

        // Unbelievably cursed special case in avmplus:
        // https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/ScriptObject.cpp#L311-L315
        self.set_value(maybe_int_property(local_name), value, activation.gc());
        Ok(())
    }

    /// Looks up a dynamic property with a number as its name. Returns `None` if there isn't any, or
    /// if this could be the name of something else.
    pub fn get_dynamic_index(self, index: ArrayIndex) -> Option<Value<'gc>> {
        let key = self.index_key(index)?;
        self.values().get(&key).map(|property| property.value)
    }

    /// Sets a dynamic property with a number as its name. Returns whether that was possible.
    pub fn set_dynamic_index(
        self,
        index: ArrayIndex,
        value: Value<'gc>,
        mc: &Mutation<'gc>,
    ) -> bool {
        let Some(key) = self.index_key(index).filter(|_| !self.is_sealed()) else {
            return false;
        };
        self.set_value(key, value, mc);
        true
    }

    pub fn index_key(self, index: ArrayIndex) -> Option<DynamicKey<'gc>> {
        let index = index.as_usize() as u32;
        (index <= MAX_U28 && !self.vtable().has_index_traits()).then_some(DynamicKey::Uint(index))
    }

    fn set_value(self, key: DynamicKey<'gc>, value: Value<'gc>, mc: &Mutation<'gc>) {
        // Not even kept results have to know about it if nothing changes
        if self.readers().is_some()
            && let Some(property) = self.values().get(&key)
            && is_same(property.value, value)
        {
            return;
        }

        self.values_mut(mc).insert(key, value);
    }

    pub fn delete_property_local(self, mc: &Mutation<'gc>, multiname: &Multiname<'gc>) -> bool {
        // TODO: FP behaves differently here in interpreter mode vs JIT mode
        if !multiname.valid_dynamic_name() {
            return false;
        }

        if let Some(name) = multiname.local_name() {
            let key = maybe_int_property(name);
            self.values_mut(mc).remove(&key);
            true
        } else {
            false
        }
    }

    #[inline(always)]
    pub fn get_slot(self, id: usize) -> Value<'gc> {
        self.0
            .slots
            .get(id)
            .cloned()
            .map(|s| s.get())
            .expect("Slot index out of bounds")
    }

    /// Set a slot by its index.
    pub fn set_slot(self, id: usize, value: Value<'gc>, mc: &Mutation<'gc>) {
        if let Some(readers) = self.readers()
            && !is_same(self.get_slot(id), value)
        {
            Readers::note_change(readers, Part::slot(id), mc);
        }

        let slots_write = field!(Gc::write(mc, self.0), ScriptObjectData, slots).as_deref();

        slots_write[id].unlock().set(value);
    }

    pub fn has_own_dynamic_property(self, name: &Multiname<'gc>) -> bool {
        if name.valid_dynamic_name()
            && let Some(name) = name.local_name()
        {
            let key = maybe_int_property(name);
            return self.values().contains_key(&key);
        }
        false
    }

    pub fn has_own_property(self, name: &Multiname<'gc>) -> bool {
        self.vtable().has_trait(name) || self.has_own_dynamic_property(name)
    }

    pub fn proto(self) -> Option<Object<'gc>> {
        self.0.proto.get()
    }

    pub fn set_proto(&self, mc: &Mutation<'gc>, proto: Object<'gc>) {
        self.note_change(Part::CONTENTS, mc);
        unlock!(Gc::write(mc, self.0), ScriptObjectData, proto).set(Some(proto));
    }

    pub fn get_next_enumerant(self, last_index: u32) -> u32 {
        self.values()
            .next(last_index as usize)
            .map(|val| val as u32)
            .unwrap_or(0)
    }

    pub fn get_enumerant_name(self, index: u32) -> Option<Value<'gc>> {
        self.values().key_at(index as usize).map(|key| match key {
            DynamicKey::String(name) => Value::String(*name),
            DynamicKey::Object(obj) => Value::Object(*obj),
            DynamicKey::Uint(val) => Value::Number(*val as f64),
        })
    }

    pub fn property_is_enumerable(self, name: AvmString<'gc>) -> bool {
        let key = maybe_int_property(name);
        self.values().get(&key).is_some_and(|prop| prop.enumerable)
    }

    pub fn set_local_property_is_enumerable(
        self,
        mc: &Mutation<'gc>,
        name: AvmString<'gc>,
        is_enumerable: bool,
    ) {
        let key = maybe_int_property(name);
        self.values_mut(mc).set_enumerable(&key, is_enumerable);
    }

    /// Get the `Class` for this object.
    pub fn instance_class(self) -> Class<'gc> {
        self.0.instance_class
    }

    /// Get the vtable for this object, if it has one.
    pub fn vtable(self) -> VTable<'gc> {
        self.0.vtable.get()
    }

    pub fn is_sealed(self) -> bool {
        self.instance_class().is_sealed()
    }

    pub fn set_vtable(&self, mc: &Mutation<'gc>, vtable: VTable<'gc>) {
        // Make sure both vtables have the same number of slots
        assert_eq!(self.vtable().slot_count(), vtable.slot_count());

        unlock!(Gc::write(mc, self.0), ScriptObjectData, vtable).set(vtable);
    }

    pub fn class_name(self) -> QName<'gc> {
        self.instance_class().name()
    }
}

impl Debug for ScriptObject<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> Result<(), std::fmt::Error> {
        f.debug_struct("ScriptObject")
            .field("name", &ScriptObjectWrapper(self.0).class_name())
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

/// General-purpose function for looking up dynamic properties on an object. This
/// is used in `ScriptObject::get_property_local`, `Value::get_property`,
/// `Value::call_property`, and `VectorObject::get_property_local`. This method
/// returns `None` when the property is found on neither the local values nor
/// the prototype.
pub fn get_dynamic_property<'gc>(
    activation: &mut Activation<'_, 'gc>,
    multiname: &Multiname<'gc>,
    local_values: Option<&DynamicMap<DynamicKey<'gc>, Value<'gc>>>,
    prototype: Option<Object<'gc>>,
    instance_class: Class<'gc>,
) -> Result<Option<Value<'gc>>, Error<'gc>> {
    if !multiname.valid_dynamic_name() {
        let error_code = if multiname.has_multiple_ns() {
            error::ReferenceErrorCode::InvalidNsRead
        } else {
            error::ReferenceErrorCode::InvalidRead
        };

        return Err(error::make_reference_error(
            activation,
            error_code,
            multiname,
            instance_class,
        ));
    }

    let Some(local_name) = multiname.local_name() else {
        // This happens for wildcard (*) multinames - they have name: `None`.
        // Flash throws #1081 for wildcards on objects, #1069 for primitives.
        // `local_values` is always `Some` for object lookups and always `None` for primitive lookups
        let error_code = if local_values.is_some() {
            error::ReferenceErrorCode::InvalidNsRead
        } else {
            error::ReferenceErrorCode::InvalidRead
        };

        return Err(error::make_reference_error(
            activation,
            error_code,
            multiname,
            instance_class,
        ));
    };

    // Unbelievably cursed special case in avmplus:
    // https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/ScriptObject.cpp#L195-L199
    let key = maybe_int_property(local_name);

    if let Some(values) = local_values {
        let value = values.get_from(multiname.place(), &key);

        if let Some(value) = value {
            return Ok(Some(value.value));
        }
    }

    // follow the prototype chain
    let mut proto = prototype;
    while let Some(this_proto) = proto {
        // First search dynamic properties
        let obj = this_proto.base();
        let values = obj.values();
        let value = values.get(&key);

        if let Some(value) = value {
            return Ok(Some(value.value));
        }

        // Special-case: `Array.prototype` is an instance of `Array`, so to make
        // sure that property lookups work correctly it, also check dynamic
        // array elements (if this prototype is an `Array`).
        //
        // This special-case doesn't apply to anything else (e.g. Vector elements).
        if let Some(array) = this_proto.as_array_object()
            && let Some(index) = ArrayIndex::from_wstr(&local_name)
            && let Some(value) = array.get_index_property(index)
        {
            return Ok(Some(value));
        }

        proto = this_proto.proto();
    }

    Ok(None)
}
