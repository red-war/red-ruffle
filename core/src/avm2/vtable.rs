use crate::avm2::activation::Activation;
use crate::avm2::error::{Error, make_error_1107};
use crate::avm2::index::parse_u32_index;
use crate::avm2::metadata::Metadata;
use crate::avm2::method::Method;
use crate::avm2::object::{ClassObject, FunctionObject, TObject};
use crate::avm2::property::{Property, PropertyClass};
use crate::avm2::property_map::PropertyMap;
use crate::avm2::scope::ScopeChain;
use crate::avm2::traits::{Trait, TraitKind};
use crate::avm2::value::{Value, ValueKey};
use crate::avm2::{Class, Multiname, Namespace, QName};
use crate::context::UpdateContext;
use crate::string::{AvmString, StringContext};
use gc_arena::barrier::{field, unlock};
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, Mutation};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Collect, Clone, Copy)]
#[collect(no_drop)]
pub struct VTable<'gc>(Gc<'gc, VTableData<'gc>>);

#[derive(Collect)]
#[collect(no_drop)]
struct VTableData<'gc> {
    scope: Option<ScopeChain<'gc>>,

    protected_namespace: Option<Namespace<'gc>>,

    /// A class has the same ones as its class object. They take a lot of memory.
    traits: Gc<'gc, ResolvedTraits<'gc>>,

    /// slot_table is indexed by `slot_id`
    slot_table: Box<[SlotInfo<'gc>]>,

    /// Indexed by `disp_id`. A subclass that only adds slots shares this with its superclass.
    method_table: Lock<Option<MethodTable<'gc>>>,
}

#[derive(Collect, Default)]
#[collect(no_drop)]
struct ResolvedTraits<'gc> {
    /// Tells these apart, even after they are gone. Those without any traits have 0.
    id: u32,

    resolved_traits: PropertyMap<'gc, Property<u32>>,

    /// Use hashmaps for the metadata tables because metadata will rarely be present on traits
    slot_metadata_table: HashMap<usize, Box<[Metadata<'gc>]>>,

    disp_metadata_table: HashMap<usize, Box<[Metadata<'gc>]>>,

    /// Whether there are traits with names that could also be indices.
    has_index_traits: bool,
}

impl PartialEq for VTable<'_> {
    fn eq(&self, other: &Self) -> bool {
        Gc::ptr_eq(self.0, other.0)
    }
}

#[derive(Collect, Clone)]
#[collect(no_drop)]
pub struct SlotInfo<'gc> {
    property_class: Lock<PropertyClass<'gc>>,
    pub default_value: Value<'gc>,
}

type MethodTable<'gc> = Gc<'gc, Box<[ClassBoundMethod<'gc>]>>;

#[derive(Collect, Clone)]
#[collect(no_drop)]
pub struct ClassBoundMethod<'gc> {
    pub super_class_obj: Option<ClassObject<'gc>>,
    scope: Option<ScopeChain<'gc>>,
    pub method: Method<'gc>,
}

impl<'gc> ClassBoundMethod<'gc> {
    pub fn scope(&self) -> ScopeChain<'gc> {
        self.scope.expect("Scope should exist here")
    }
}

impl<'gc> VTable<'gc> {
    pub fn empty(mc: &Mutation<'gc>) -> Self {
        VTable(Gc::new(
            mc,
            VTableData {
                scope: None,
                protected_namespace: None,
                traits: Gc::new(mc, Default::default()),
                slot_table: Default::default(),
                method_table: Default::default(),
            },
        ))
    }

    /// Builds a new vtable by calculating the flattened list of instance traits
    /// that this class maintains.
    pub fn new(
        defining_class_def: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: Option<ScopeChain<'gc>>,
        superclass_vtable: Option<Self>,
        mc: &Mutation<'gc>,
    ) -> Result<Self, VTableInitError> {
        Self::init_vtable(
            defining_class_def,
            super_class_obj,
            scope,
            superclass_vtable,
            None,
            mc,
        )
    }

    /// Like `VTable::new`, but also copies properties from the defining class' interfaces.
    pub fn new_with_interface_properties(
        defining_class_def: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: Option<ScopeChain<'gc>>,
        superclass_vtable: Option<Self>,
        context: &UpdateContext<'gc>,
    ) -> Result<Self, VTableInitError> {
        Self::init_vtable(
            defining_class_def,
            super_class_obj,
            scope,
            superclass_vtable,
            Some(context),
            context.gc(),
        )
    }

    /// Builds the vtable of the instances of a class object. It's the same as the one that the class
    /// already has, except that its methods know their scope.
    pub fn new_for_class_object(
        class: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: ScopeChain<'gc>,
        context: &UpdateContext<'gc>,
    ) -> Result<Self, VTableInitError> {
        let superclass_vtable = super_class_obj.map(|class| class.instance_vtable());
        let has_same_superclass = match (superclass_vtable, class.super_class()) {
            (Some(vtable), Some(class)) => {
                Gc::ptr_eq(vtable.0.traits, class.vtable(context).0.traits)
            }
            (None, None) => true,
            _ => false,
        };
        if !has_same_superclass {
            return Self::new_with_interface_properties(
                class,
                super_class_obj,
                Some(scope),
                superclass_vtable,
                context,
            );
        }

        let class_vtable = class.vtable(context);
        let method_table = Self::inherited_methods(class, superclass_vtable).or_else(|| {
            let inherited = superclass_vtable.map_or(&[][..], Self::methods);
            let methods = class_vtable.methods();
            if methods.is_empty() {
                return None;
            }
            let entries = methods
                .iter()
                .enumerate()
                .map(|(disp_id, entry)| match inherited.get(disp_id) {
                    Some(inherited) if inherited.method == entry.method => inherited.clone(),
                    _ => ClassBoundMethod {
                        super_class_obj,
                        scope: Some(scope),
                        method: entry.method,
                    },
                })
                .collect();
            Some(Gc::new(context.gc(), entries))
        });
        Ok(VTable(Gc::new(
            context.gc(),
            VTableData {
                scope: Some(scope),
                protected_namespace: class_vtable.0.protected_namespace,
                traits: class_vtable.0.traits,
                slot_table: class_vtable.0.slot_table.clone(),
                method_table: Lock::new(method_table),
            },
        )))
    }

    fn traits(self) -> &'gc ResolvedTraits<'gc> {
        Gc::as_ref(Gc::as_ref(self.0).traits)
    }

    pub fn resolved_traits(
        self,
    ) -> impl Iterator<Item = (AvmString<'gc>, Namespace<'gc>, Property)> + use<'gc> {
        self.traits()
            .resolved_traits
            .iter()
            .map(|(name, ns, property)| (name, ns, (*property).into()))
    }

    pub fn get_metadata_for_slot(self, slot_id: usize) -> Option<&'gc [Metadata<'gc>]> {
        self.traits()
            .slot_metadata_table
            .get(&slot_id)
            .map(|v| &**v)
    }

    pub fn get_metadata_for_disp(self, disp_id: usize) -> Option<&'gc [Metadata<'gc>]> {
        self.traits()
            .disp_metadata_table
            .get(&disp_id)
            .map(|v| &**v)
    }

    pub fn slot_class_name(
        self,
        context: &mut StringContext<'gc>,
        slot_id: usize,
    ) -> AvmString<'gc> {
        self.0
            .slot_table
            .get(slot_id)
            .expect("Invalid slot ID")
            .property_class
            .get()
            .get_name(context)
    }

    pub fn get_trait(self, name: &Multiname<'gc>) -> Option<Property> {
        let id = self.traits().id;
        if let Some(property) = name.cached_trait(id) {
            return property;
        }

        let property = if name.is_attribute() {
            None
        } else {
            let resolved_traits = &self.traits().resolved_traits;
            resolved_traits
                .get_for_multiname(name)
                .map(|property| (*property).into())
        };
        name.cache_trait(id, property);
        property
    }

    /// Whether an index could be the name of a trait.
    pub fn has_index_traits(self) -> bool {
        self.traits().has_index_traits
    }

    /// Coerces `value` to the type of the slot with id `slot_id`
    pub fn coerce_trait_value(
        self,
        slot_id: usize,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let mut slot_class = self.0.slot_table[slot_id].property_class.get();

        let (value, changed) = slot_class.coerce(activation, value)?;

        // Calling coerce modified `PropertyClass` to cache the class lookup,
        // so store the new value back in the vtable.
        if changed {
            self.set_slot_class(activation.gc(), slot_id, slot_class);
        }
        Ok(value)
    }

    pub fn has_trait(self, name: &Multiname<'gc>) -> bool {
        self.traits()
            .resolved_traits
            .get_for_multiname(name)
            .is_some()
    }

    fn inherited_methods(class: Class<'gc>, superclass: Option<Self>) -> Option<MethodTable<'gc>> {
        let methods = superclass?.0.method_table.get()?;
        if class.traits().iter().any(|t| t.as_method().is_some()) {
            return None;
        }
        Some(methods)
    }

    #[inline]
    fn methods(self) -> &'gc [ClassBoundMethod<'gc>] {
        self.0
            .method_table
            .get()
            .map_or(&[], |table| Gc::as_ref(table).as_ref())
    }

    pub fn get_method(self, disp_id: usize) -> Option<Method<'gc>> {
        self.get_full_method(disp_id).map(|entry| entry.method)
    }

    #[inline]
    pub fn get_full_method(self, disp_id: usize) -> Option<&'gc ClassBoundMethod<'gc>> {
        self.methods().get(disp_id)
    }

    pub fn slot_count(self) -> usize {
        self.0.slot_table.len()
    }

    pub fn slot_table(&self) -> &[SlotInfo<'gc>] {
        &self.0.slot_table
    }

    pub fn slot_class(self, slot_id: usize) -> Option<PropertyClass<'gc>> {
        self.0
            .slot_table
            .get(slot_id)
            .map(|e| e.property_class.get())
    }

    pub fn set_slot_class(self, mc: &Mutation<'gc>, slot_id: usize, value: PropertyClass<'gc>) {
        let slots = field!(Gc::write(mc, self.0), VTableData, slot_table).as_deref();
        let slot = &slots[slot_id];
        let slot = unlock!(slot, SlotInfo, property_class);

        slot.set(value);
    }

    pub fn replace_scopes_with(self, mc: &Mutation<'gc>, new_scope: ScopeChain<'gc>) {
        // During bootstrap only Object's table changes, not any tables inherited from it.
        if let Some(table) = self.0.method_table.get() {
            let mut methods = (*table).clone();
            for entry in methods.iter_mut() {
                entry.scope = Some(new_scope);
            }
            let table = Gc::new(mc, methods);
            unlock!(Gc::write(mc, self.0), VTableData, method_table).set(Some(table));
        }
    }

    fn has_auto_assigned_slots(class: Class<'gc>) -> bool {
        let Some(defining_tunit) = class.translation_unit() else {
            return false;
        };
        // If the superclass of this class comes from a
        // different ABC, and it has a non-zero slot count,
        // the slots for this vtable are auto-assigned.
        std::iter::successors(class.super_class(), |class| class.super_class()).any(|super_class| {
            super_class
                .translation_unit()
                .is_some_and(|super_tunit| !defining_tunit.same_abc(super_tunit))
                && super_class.slot_count() != 0
        })
    }

    /// Works out how many slots the vtable of a class has. Fails if there can't be one, because of
    /// slots with the same ID.
    pub fn count_slots(class: Class<'gc>) -> Result<usize, VTableInitError> {
        let first_slot_offset = class.super_class().map_or(0, |class| class.slot_count());
        let force_auto_assign_slots = Self::has_auto_assigned_slots(class);

        // This has to do the same as `init_vtable`
        let mut is_used = Vec::new();
        for trait_data in class.traits() {
            let (TraitKind::Slot { slot_id, .. }
            | TraitKind::Const { slot_id, .. }
            | TraitKind::Class { slot_id, .. }) = trait_data.kind()
            else {
                continue;
            };
            if *slot_id == 0 || force_auto_assign_slots {
                is_used.push(true);
                continue;
            }
            let slot_id = (slot_id - 1)
                .checked_sub(first_slot_offset)
                .ok_or(VTableInitError::SlotConflict)?;
            if slot_id >= is_used.len() {
                is_used.resize(slot_id + 1, false);
            }
            if std::mem::replace(&mut is_used[slot_id], true) {
                return Err(VTableInitError::SlotConflict);
            }
        }
        Ok(first_slot_offset + is_used.len())
    }

    fn init_vtable(
        defining_class_def: Class<'gc>,
        super_class_obj: Option<ClassObject<'gc>>,
        scope: Option<ScopeChain<'gc>>,
        superclass_vtable: Option<Self>,
        interface_context: Option<&UpdateContext<'gc>>,
        mc: &Mutation<'gc>,
    ) -> Result<Self, VTableInitError> {
        // Let's talk about slot_ids and disp_ids.
        // Specification is one thing, but reality is another.

        // disp_id in FP:
        // It appears that FP completely ignores it and assigns values on its own.
        // Any attempt to use `callmethod` opcode to observe the disp_id fails
        // with VerifyError.
        //
        // disp_id in Ruffle:
        // Let's just do the same. We could go the easy way and always-increment,
        // but reusing same disp_id for overriding virtual methods is a nice idea,
        // both for space savings and lets us still use call_method() internally
        // for virtual dispatch when it's safe to do so.
        // And let's error on every `callmethod` opcode and hope it never ever happens.

        // slot_id in FP:
        // It's a bit more complex here.
        //
        // If class and superclass come from the same ABC (constant pool) or superclass has no slots,
        // then slot_ids are respected; conflicts result in VerifyError.
        // You are only allowed to call `getslot` on the object if calling method,
        // callee's class and all subclasses come from the same ABC (constant pool).
        // (or class has no slots, but then `getslot` fails verification anyway as it's out-of-range)
        //
        // If class and superclass come from different ABC (constant pool) and superclass has slots,
        // then subclass's slot_ids are ignored and assigned automatically.
        // ignored, as in: even if trait's slot_id conflicts, it's not verified at all.
        //
        // In practice, this all means that compiler is allowed to use `getslot`
        // or affect/observe slots in any other way only on classes
        // it had 100% control over slot layout of, on the entire class hierarchy.
        //
        // (*in particular, trying to use `getslot` in script initializer
        //   on class defined in same script also throws VerifyError;
        //   not sure why it's treated as "different constant pool")

        // slot_id in Ruffle:
        // Currently we don't really have ability to "compare abc between
        // methods/activations/traits/etc", so let's do something simpler.
        // We try to respect slot_id whenever possible, but if a conflict arises,
        // let's just auto-assign a higher one.
        // The logic is that if we ever see a conflict, either it's a class that
        // wouldn't have passed verification in the first place, or trying to observe
        // such slot with `getslot` wouldn't have passed verification in the first place.
        // So such SWFs shouldn't be encountered in the wild.
        //
        // Worst-case is that someone can hand-craft such an SWF specifically for Ruffle
        // and be able to access private class members with `getslot/setslot,
        // so long-term it's still something we should verify.
        // (and it's far from the only verification check we lack anyway)

        let mut resolved_traits = PropertyMap::new();
        let mut slot_metadata_table = HashMap::new();
        let mut disp_metadata_table = HashMap::new();
        let mut slot_table = Vec::new();
        let inherited = Self::inherited_methods(defining_class_def, superclass_vtable);
        let mut method_table = Vec::new();

        // Subclasses cannot "override" slots in superclasses, so we only
        // maintain the list of slots that were declared by the subclass. At the
        // end of this method, we will append this list to `slot_table`.
        let mut new_slots = Vec::new();
        let mut first_slot_offset = 0;
        let force_auto_assign_slots = Self::has_auto_assigned_slots(defining_class_def);

        if let Some(superclass_vtable) = superclass_vtable {
            resolved_traits = superclass_vtable.traits().resolved_traits.clone();
            slot_metadata_table = superclass_vtable.traits().slot_metadata_table.clone();
            disp_metadata_table = superclass_vtable.traits().disp_metadata_table.clone();
            slot_table.extend_from_slice(&superclass_vtable.0.slot_table);
            if inherited.is_none() {
                method_table.extend_from_slice(superclass_vtable.methods());
            }

            first_slot_offset = superclass_vtable.slot_count();

            if let Some(protected_namespace) = defining_class_def.protected_namespace()
                && let Some(super_protected_namespace) = superclass_vtable.0.protected_namespace
            {
                // Copy all protected traits from superclass
                // but with this class's protected namespace
                for (local_name, ns, prop) in superclass_vtable.traits().resolved_traits.iter() {
                    if ns.exact_version_match(super_protected_namespace) {
                        let new_name = QName::new(protected_namespace, local_name);
                        resolved_traits.insert(new_name, *prop);
                    }
                }
            }
        }

        for trait_data in defining_class_def.traits() {
            match trait_data.kind() {
                TraitKind::Method { method, .. } => {
                    let entry = ClassBoundMethod {
                        super_class_obj,
                        scope,
                        method: *method,
                    };
                    match resolved_traits.get(trait_data.name()) {
                        Some(Property::Method { disp_id, .. }) => {
                            let disp_id = *disp_id as usize;
                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }

                            method_table[disp_id] = entry;
                        }
                        // note: ideally overwriting other property types
                        // should be a VerifyError
                        None => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            resolved_traits
                                .insert(trait_data.name(), Property::new_method(disp_id));

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        _ => unreachable!(
                            "`Class::validate_class` ensures overridden trait is correct"
                        ),
                    }
                }
                TraitKind::Getter { method, .. } => {
                    let entry = ClassBoundMethod {
                        super_class_obj,
                        scope,
                        method: *method,
                    };
                    match resolved_traits.get_mut(trait_data.name()) {
                        Some(Property::Virtual {
                            get: Some(disp_id), ..
                        }) => {
                            let disp_id = *disp_id as usize;
                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }

                            method_table[disp_id] = entry;
                        }
                        Some(Property::Virtual { get, .. }) => {
                            let disp_id = method_table.len();
                            *get = Some(disp_id as u32);
                            method_table.push(entry);

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        None => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            resolved_traits
                                .insert(trait_data.name(), Property::new_getter(disp_id));

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        _ => unreachable!(
                            "`Class::validate_class` ensures overridden trait is correct"
                        ),
                    }
                }
                TraitKind::Setter { method, .. } => {
                    let entry = ClassBoundMethod {
                        super_class_obj,
                        scope,
                        method: *method,
                    };
                    match resolved_traits.get_mut(trait_data.name()) {
                        Some(Property::Virtual {
                            set: Some(disp_id), ..
                        }) => {
                            let disp_id = *disp_id as usize;
                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }

                            method_table[disp_id] = entry;
                        }
                        Some(Property::Virtual { set, .. }) => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            *set = Some(disp_id as u32);

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        None => {
                            let disp_id = method_table.len();
                            method_table.push(entry);
                            resolved_traits
                                .insert(trait_data.name(), Property::new_setter(disp_id));

                            if let Some(metadata) = trait_data.metadata() {
                                disp_metadata_table.insert(disp_id, metadata);
                            }
                        }
                        _ => unreachable!(
                            "`Class::validate_class` ensures overridden trait is correct"
                        ),
                    }
                }
                TraitKind::Slot { slot_id, .. }
                | TraitKind::Const { slot_id, .. }
                | TraitKind::Class { slot_id, .. } => {
                    let slot_id = *slot_id;

                    let default_value = trait_to_default_value(trait_data);

                    let prop_class = match trait_data.kind() {
                        TraitKind::Slot { slot_type, .. } | TraitKind::Const { slot_type, .. } => {
                            *slot_type
                        }
                        TraitKind::Class { class, .. } => PropertyClass::Class(
                            class.c_class().expect("Trait should hold an i_class"),
                        ),
                        _ => unreachable!(),
                    };

                    let slot_info = SlotInfo {
                        property_class: Lock::new(prop_class),
                        default_value,
                    };

                    let new_slot_id = if slot_id == 0 || force_auto_assign_slots {
                        new_slots.push(Some(slot_info));
                        new_slots.len() - 1
                    } else {
                        // it's non-zero, so let's turn it from 1-based to 0-based.
                        let slot_id = slot_id - 1;
                        if slot_id < first_slot_offset {
                            // Conflict: subclass attempted to use slot id of
                            // slot in superclass
                            return Err(VTableInitError::SlotConflict);
                        }

                        // now make the slot id relative to the start of this
                        // subclass's slots
                        let slot_id = slot_id - first_slot_offset;

                        if let Some(Some(_)) = new_slots.get(slot_id) {
                            // Conflict: subclass attempted to use slot id that
                            // it already used
                            return Err(VTableInitError::SlotConflict);
                        } else {
                            if slot_id >= new_slots.len() {
                                new_slots.resize(slot_id + 1, None);
                            }
                            new_slots[slot_id] = Some(slot_info);

                            slot_id
                        }
                    };

                    // Convert new_slot_id to an absolute slot id
                    let new_slot_id = new_slot_id + first_slot_offset;

                    if let Some(metadata) = trait_data.metadata() {
                        slot_metadata_table.insert(new_slot_id, metadata);
                    }

                    let property = match trait_data.kind() {
                        TraitKind::Slot { .. } => Property::new_slot(new_slot_id),
                        TraitKind::Const { .. } | TraitKind::Class { .. } => {
                            Property::new_const_slot(new_slot_id)
                        }
                        _ => unreachable!(),
                    };

                    resolved_traits.insert(trait_data.name(), property);
                }
            }
        }

        // Append the new slots to the slot table now.
        for slot in new_slots {
            if let Some(slot) = slot {
                slot_table.push(slot);
            } else {
                // Gaps in the slot numbering are filled with a default
                // `*`-typed slot, matching avmplus behavior.
                slot_table.push(SlotInfo {
                    property_class: Lock::new(PropertyClass::Any),
                    default_value: Value::Undefined,
                });
            }
        }

        static LAST_ID: AtomicU32 = AtomicU32::new(0);

        if let Some(context) = interface_context {
            Self::copy_interface_properties(&mut resolved_traits, defining_class_def, context);
        }

        let has_index_traits = resolved_traits
            .iter()
            .any(|(name, _, _)| parse_u32_index(&name, u32::MAX).is_some());

        let traits = ResolvedTraits {
            id: LAST_ID.fetch_add(1, Ordering::Relaxed) + 1,
            resolved_traits,
            slot_metadata_table,
            disp_metadata_table,
            has_index_traits,
        };
        Ok(VTable(Gc::new(
            mc,
            VTableData {
                scope,
                protected_namespace: defining_class_def.protected_namespace(),
                traits: Gc::new(mc, traits),
                slot_table: slot_table.into_boxed_slice(),
                method_table: Lock::new(inherited.or_else(|| {
                    (!method_table.is_empty()).then(|| Gc::new(mc, method_table.into_boxed_slice()))
                })),
            },
        )))
    }

    fn copy_interface_properties(
        resolved_traits: &mut PropertyMap<'gc, Property<u32>>,
        class: Class<'gc>,
        context: &UpdateContext<'gc>,
    ) {
        // FIXME - we should only be copying properties for newly-implemented
        // interfaces (i.e. those that were not already implemented by the superclass)
        // Otherwise, our behavior diverges from Flash Player in certain cases.
        // See the ignored test 'tests/tests/swfs/avm2/weird_superinterface_properties/'
        let internal_ns = context.avm2.namespaces.public_vm_internal();
        for interface in class.all_interfaces() {
            for interface_trait in interface.traits() {
                let interface_name = interface_trait.name();
                if !interface_name.namespace().is_public_unnamed() {
                    let public_name = QName::new(internal_ns, interface_name.local_name());
                    if let Some(prop) = resolved_traits.get(public_name).copied() {
                        resolved_traits.insert(interface_name, prop);
                    }
                }
            }
        }
    }

    /// Retrieve a bound instance method suitable for use as a value.
    ///
    /// This returns the bound `FunctionObject` itself. If a bound method for
    /// the given receiver and method has already been created, this method
    /// will return the existing one instead of creating a new one.
    ///
    /// It is the caller's responsibility to ensure that the `receiver` passed
    /// to this method is not Value::Null or Value::Undefined.
    pub fn get_or_init_bound_method(
        self,
        context: &mut UpdateContext<'gc>,
        receiver: Value<'gc>,
        disp_id: usize,
    ) -> FunctionObject<'gc> {
        let full_method = self.get_full_method(disp_id).expect("Valid disp id passed");

        let bind = |context: &mut UpdateContext<'gc>| {
            FunctionObject::from_method(
                context,
                full_method.method,
                full_method.scope(),
                Some(receiver),
                full_method.super_class_obj,
            )
        };

        // Objects hold on to the methods bound to them, so that both can be freed together. That's
        // not necessary for classes, which live as long as their methods, and can have many.
        if let Value::Object(object) = receiver
            && object.as_class_object().is_none()
        {
            let object = object.base();
            return object.bound_method(full_method.method).unwrap_or_else(|| {
                let bound_method = bind(context);
                object.add_bound_method(context.gc(), bound_method);
                bound_method
            });
        }

        let mc = context.gc();
        let mut bound_methods = full_method.method.bound_methods(mc);
        *bound_methods
            .entry(ValueKey(receiver))
            .or_insert_with(|| bind(context))
    }

    pub fn public_properties(self) -> impl Iterator<Item = (AvmString<'gc>, Property)> {
        self.resolved_traits()
            .filter(|(_, ns, _)| ns.is_public_unnamed())
            .map(|(name, _, prop)| (name, prop))
    }
}

#[derive(Debug)]
pub enum VTableInitError {
    SlotConflict,
}

impl VTableInitError {
    pub fn into_avm<'gc>(self, activation: &mut Activation<'_, 'gc>) -> Error<'gc> {
        match self {
            VTableInitError::SlotConflict => make_error_1107(activation),
        }
    }
}

fn trait_to_default_value<'gc>(trait_data: &Trait<'gc>) -> Value<'gc> {
    match trait_data.kind() {
        TraitKind::Slot { default_value, .. } => *default_value,
        TraitKind::Const { default_value, .. } => *default_value,
        TraitKind::Class { .. } => Value::Null,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::ScopeChain;
    use crate::player::PlayerBuilder;
    use crate::tag_utils::SwfMovieData;

    #[test]
    fn inherited_methods_keep_their_original_scopes() {
        let player = PlayerBuilder::new()
            .with_movie(SwfMovieData::empty(10, None))
            .build();
        let mut player = player.lock().unwrap();
        player.mutate_with_update_context(|context| {
            let classes = context.avm2.classes();
            let parent = classes.ioerror.instance_vtable();
            let child = classes.eoferror.instance_vtable();
            let original = parent.methods();
            assert!(!original.is_empty());
            assert!(std::ptr::eq(original, child.methods()));

            let scope = ScopeChain::new(context.avm2.stage_domain());
            parent.replace_scopes_with(context.gc(), scope);
            assert!(!std::ptr::eq(original, parent.methods()));
            assert!(std::ptr::eq(original, child.methods()));
        });
    }
}
