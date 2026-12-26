//! Object representation for `flash.utils.Dictionary`

use crate::avm2::Error;
use crate::avm2::activation::Activation;
use crate::avm2::dynamic_map::{DynamicKey, DynamicMap};
use crate::avm2::index::ArrayIndex;
use crate::avm2::memo::Part;
use crate::avm2::object::script_object::ScriptObjectData;
use crate::avm2::object::{ClassObject, Object, TObject, WeakObject};
use crate::avm2::value::Value;
use crate::string::AvmString;
use core::fmt;
use gc_arena::barrier::unlock;
use gc_arena::lock::RefLock;
use gc_arena::{Collect, Gc, GcWeak, Mutation};
use ruffle_common::utils::HasPrefixField;
use std::cell::RefMut;
use std::hash::{Hash, Hasher};

/// Tells the indices of the enumerants in `WeakEntries` from those in the base object.
const WEAK_ENTRY: u32 = 1 << 30;

/// A class instance allocator that allocates Dictionary objects.
#[inline(never)] // Has it have a single address, see `Activation::watch_construction`
pub fn dictionary_allocator<'gc>(
    class: ClassObject<'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Result<Object<'gc>, Error<'gc>> {
    let base = ScriptObjectData::new(class);

    Ok(DictionaryObject(Gc::new(
        activation.gc(),
        DictionaryObjectData {
            base,
            weak_entries: RefLock::new(None),
        },
    ))
    .into())
}

/// An object that allows associations between objects and values.
///
/// This is implemented by way of "object space", parallel to the property
/// space that ordinary properties live in. This space has no namespaces, and
/// keys are objects instead of strings.
#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct DictionaryObject<'gc>(pub Gc<'gc, DictionaryObjectData<'gc>>);

#[derive(Clone, Collect, Copy, Debug)]
#[collect(no_drop)]
pub struct DictionaryObjectWeak<'gc>(pub GcWeak<'gc, DictionaryObjectData<'gc>>);

impl fmt::Debug for DictionaryObject<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DictionaryObject")
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

#[derive(Clone, Collect, HasPrefixField)]
#[collect(no_drop)]
#[repr(C, align(8))]
pub struct DictionaryObjectData<'gc> {
    /// Base script object
    base: ScriptObjectData<'gc>,

    /// The object space, if the dictionary has weak keys. Otherwise, that's part of the base object.
    weak_entries: RefLock<Option<WeakEntries<'gc>>>,
}

#[derive(Clone, Collect)]
#[collect(no_drop)]
struct WeakEntries<'gc> {
    /// A value of `None` stands for the key itself. Some movies have a dictionary like that for all
    /// the objects of some kind, which would never go away because of the values otherwise.
    map: DynamicMap<WeakKey<'gc>, Option<Value<'gc>>>,

    /// How many entries there have to be for those whose keys are gone to be removed.
    max_len: usize,
}

/// An object that can go away in spite of being the key of something.
#[derive(Clone, Copy, Collect)]
#[collect(no_drop)]
struct WeakKey<'gc>(WeakObject<'gc>);

impl<'gc> WeakKey<'gc> {
    fn is_gone(self, mc: &Mutation<'gc>) -> bool {
        self.0.upgrade(mc).is_none()
    }
}

impl PartialEq for WeakKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        // Even if the object is gone, nothing else can have its address as long as this is there
        std::ptr::eq(self.0.as_ptr(), other.0.as_ptr())
    }
}

impl Eq for WeakKey<'_> {}

impl Hash for WeakKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.as_ptr().hash(state);
    }
}

impl<'gc> WeakEntries<'gc> {
    const MIN_MAX_LEN: usize = 8;

    fn insert(&mut self, name: Object<'gc>, value: Value<'gc>, mc: &Mutation<'gc>) {
        if self.map.len() >= self.max_len {
            self.map.retain_keys(|key| !key.is_gone(mc));
            self.max_len = (self.map.len() * 2).max(Self::MIN_MAX_LEN);
        }
        let is_itself = matches!(value, Value::Object(object) if Object::ptr_eq(object, name));
        let value = (!is_itself).then_some(value);
        self.map.insert(WeakKey(name.downgrade()), value);
    }
}

impl<'gc> DictionaryObject<'gc> {
    /// Has objects not stay just because they are a key in here.
    pub fn use_weak_keys(self, mc: &Mutation<'gc>) {
        let weak_entries = unlock!(Gc::write(mc, self.0), DictionaryObjectData, weak_entries);
        weak_entries.replace(Some(WeakEntries {
            map: DynamicMap::new(),
            max_len: WeakEntries::MIN_MAX_LEN,
        }));
    }

    pub fn has_weak_keys(self) -> bool {
        self.0.weak_entries.borrow().is_some()
    }

    fn weak_entries_mut(self, mc: &Mutation<'gc>) -> Option<RefMut<'gc, WeakEntries<'gc>>> {
        if !self.has_weak_keys() {
            return None;
        }

        self.base().note_change(Part::CONTENTS, mc);
        let weak_entries = unlock!(Gc::write(mc, self.0), DictionaryObjectData, weak_entries);
        RefMut::filter_map(weak_entries.borrow_mut(), Option::as_mut).ok()
    }

    /// Removes what is left of the entries whose keys are gone.
    fn remove_unused_entries(self, mc: &Mutation<'gc>) {
        let has_unused = match &*self.0.weak_entries.borrow() {
            Some(entries) => entries.map.keys().any(|key| key.is_gone(mc)),
            None => false,
        };
        if has_unused && let Some(mut entries) = self.weak_entries_mut(mc) {
            entries.map.retain_keys(|key| !key.is_gone(mc));
        }
    }

    /// Retrieve a value in the dictionary's object space.
    pub fn get_property_by_object(self, name: Object<'gc>) -> Value<'gc> {
        let base = self.base();
        let value = match &*self.0.weak_entries.borrow() {
            Some(entries) => {
                let entry = entries.map.get(&WeakKey(name.downgrade()));
                entry.map(|v| v.value.unwrap_or(name.into()))
            }
            None => {
                let values = base.values();
                values.get(&DynamicKey::Object(name)).map(|v| v.value)
            }
        };
        value.unwrap_or(Value::Undefined)
    }

    /// Set a value in the dictionary's object space.
    pub fn set_property_by_object(self, name: Object<'gc>, value: Value<'gc>, mc: &Mutation<'gc>) {
        if let Some(mut entries) = self.weak_entries_mut(mc) {
            entries.insert(name, value, mc);
        } else {
            self.base()
                .values_mut(mc)
                .insert(DynamicKey::Object(name), value);
        }
    }

    /// Delete a value from the dictionary's object space.
    pub fn delete_property_by_object(self, name: Object<'gc>, mc: &Mutation<'gc>) {
        if let Some(mut entries) = self.weak_entries_mut(mc) {
            entries.map.remove(&WeakKey(name.downgrade()));
        } else {
            self.base().values_mut(mc).remove(&DynamicKey::Object(name));
        }
    }

    pub fn has_property_by_object(self, name: Object<'gc>) -> bool {
        match &*self.0.weak_entries.borrow() {
            Some(entries) => entries.map.contains_key(&WeakKey(name.downgrade())),
            None => self.base().values().contains_key(&DynamicKey::Object(name)),
        }
    }
}

impl<'gc> TObject<'gc> for DictionaryObject<'gc> {
    fn gc_base(&self) -> Gc<'gc, ScriptObjectData<'gc>> {
        HasPrefixField::as_prefix_gc(self.0)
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

    // Calling `setPropertyIsEnumerable` on a `Dictionary` has no effect -
    // stringified properties are always enumerable.
    fn set_local_property_is_enumerable(
        &self,
        _mc: &Mutation<'gc>,
        _name: AvmString<'gc>,
        _is_enumerable: bool,
    ) {
    }

    fn get_next_enumerant(
        self,
        last_index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<u32, Error<'gc>> {
        let mut last_weak_index = last_index & !WEAK_ENTRY;
        if last_index == last_weak_index {
            let next_index = self.base().get_next_enumerant(last_index);
            if next_index != 0 {
                return Ok(next_index);
            }

            // Nothing else can go away before the script is done with all of them
            last_weak_index = 0;
            self.remove_unused_entries(activation.gc());
        }

        let entries = self.0.weak_entries.borrow();
        let next_index = entries
            .as_ref()
            .and_then(|entries| entries.map.next(last_weak_index as usize));
        Ok(next_index.map_or(0, |index| index as u32 | WEAK_ENTRY))
    }

    fn get_enumerant_name(
        self,
        index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let name = if index & WEAK_ENTRY == 0 {
            self.base().get_enumerant_name(index)
        } else {
            let index = (index & !WEAK_ENTRY) as usize;
            let entries = self.0.weak_entries.borrow();
            let key = entries.as_ref().and_then(|e| e.map.key_at(index));
            key.and_then(|key| key.0.upgrade(activation.gc()))
                .map(Value::Object)
        };
        Ok(name.unwrap_or(Value::Null))
    }

    fn get_enumerant_value(
        self,
        index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        if index & WEAK_ENTRY != 0 {
            let weak_index = (index & !WEAK_ENTRY) as usize;
            let entries = self.0.weak_entries.borrow();
            return match entries.as_ref().and_then(|e| e.map.value_at(weak_index)) {
                Some(Some(value)) => Ok(*value),
                Some(None) => self.get_enumerant_name(index, activation),
                None => Ok(Value::Undefined),
            };
        }

        Ok(*self
            .base()
            .values()
            .value_at(index as usize)
            .unwrap_or(&Value::Undefined))
    }
}
