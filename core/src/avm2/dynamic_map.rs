use crate::avm2::object::Object;
use crate::string::AvmString;
use fnv::FnvHasher;
use gc_arena::Collect;
use hashbrown::HashTable;
use hashbrown::hash_table::Entry;
use std::cell::Cell;
use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher};

#[derive(Debug, Collect, Copy, Clone)]
#[collect(no_drop)]
pub struct DynamicProperty<V> {
    pub value: V,
    pub enumerable: bool,
}

#[derive(Eq, PartialEq, Copy, Clone, Collect)]
#[collect(no_drop)]
pub enum DynamicKey<'gc> {
    String(AvmString<'gc>),
    // When the name parses as a non-negative integer, we use that integer as the key
    // See `ScriptObject::get_property_local` and `ScriptObject::set_property_local`.
    // This is observable when iterating over the object keys, as the key
    // can be `number`
    Uint(u32),
    Object(Object<'gc>),
}

impl Hash for DynamicKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // This decides about the order that properties are enumerated in
        let hash_value = |discriminant: isize, value: &dyn Fn(&mut FnvHasher)| {
            let mut hasher = FnvHasher::default();
            hasher.write_isize(discriminant);
            value(&mut hasher);
            hasher.finish() as u32
        };
        state.write_u32(match self {
            Self::String(string) => string.cached_hash(|s| hash_value(0, &|h| s.hash(h))),
            Self::Uint(value) => hash_value(1, &|h| h.write_u32(*value)),
            Self::Object(object) => hash_value(2, &|h| object.hash(h)),
        });
    }
}

/// Takes the hashes that keys have worked out themselves.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        // The position in a table comes from the lower bits, but a part of the upper ones is used too
        self.0 | (self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) & !u64::from(u32::MAX))
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut hasher = FnvHasher::with_key(self.0);
        hasher.write(bytes);
        self.0 = hasher.finish();
    }

    fn write_u32(&mut self, hash: u32) {
        self.0 = hash.into();
    }
}

/// Where a key was in the last map that it has been looked up in, see `DynamicMap::get_from`.
#[derive(Clone, Default, Debug, Collect)]
#[collect(require_static)]
pub struct Place(Cell<u32>);

/// A HashMap designed for dynamic properties on an object.
///
/// Every object has one of these, but most of them don't have any dynamic properties. So this only
/// allocates the table once there are some.
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
pub struct DynamicMap<K, V>(Option<Box<Storage<K, V>>>);

/// Single-property objects are common, for example records in an array. Keep the entry in
/// the space that would otherwise hold the hash table, until a second key is added.
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
enum Storage<K, V> {
    One {
        pair: (K, DynamicProperty<V>),
        #[collect(require_static)]
        enumerating: Cell<bool>,
    },
    Many(Table<K, V>),
}

/// Uses `HashTable` directly to expose stable bucket indices, which are
/// needed for correct iteration when entries are added or removed mid-iteration.
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
struct Table<K, V> {
    table: HashTable<(K, DynamicProperty<V>)>,
    // The last index that was given back to flash
    #[collect(require_static)]
    public_index: Cell<usize>,
    // The actual bucket index that represents where an item is in the table
    #[collect(require_static)]
    real_index: Cell<usize>,
}

impl<K: Eq + Hash, V> Default for DynamicMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

fn hash_key<K: Hash>(key: &K) -> u64 {
    BuildHasherDefault::<KeyHasher>::default().hash_one(key)
}

impl<K: Eq + Hash, V> DynamicMap<K, V> {
    pub fn new() -> Self {
        Self(None)
    }

    fn table_mut(&mut self) -> &mut HashTable<(K, DynamicProperty<V>)> {
        let empty = || {
            Storage::Many(Table {
                table: HashTable::new(),
                public_index: Cell::new(0),
                real_index: Cell::new(0),
            })
        };
        let storage = self.0.get_or_insert_with(|| Box::new(empty()));
        let old = matches!(**storage, Storage::One { .. })
            .then(|| std::mem::replace(&mut **storage, empty()));
        let Storage::Many(table) = &mut **storage else {
            unreachable!()
        };
        if let Some(Storage::One { pair, enumerating }) = old {
            let hash = hash_key(&pair.0);
            table.table.insert_unique(hash, pair, |(k, _)| hash_key(k));
            // If a loop is in progress, keep its cursor on the original key, even when a new
            // property will occupy an earlier bucket.
            if enumerating.get() {
                table.public_index.set(1);
                table
                    .real_index
                    .set(table.table.find_bucket_index(hash, |_| true).unwrap());
            }
        }
        &mut table.table
    }

    /// Makes sure that the given number of properties can be added without another table allocation.
    pub fn reserve(&mut self, additional: usize) {
        if additional > 1 || (additional == 1 && !self.is_empty()) {
            self.table_mut().reserve(additional, |(k, _)| hash_key(k));
        }
    }

    pub fn get(&self, key: &K) -> Option<&DynamicProperty<V>> {
        match self.0.as_deref()? {
            Storage::One { pair: (k, v), .. } => (k == key).then_some(v),
            Storage::Many(table) => table
                .table
                .find(hash_key(key), |(k, _)| k == key)
                .map(|(_, v)| v),
        }
    }

    /// Like `get`, but first looks where another map had this key. Those that have been filled in the
    /// same way have it at the same place, so there's often no need to search for it.
    #[inline]
    pub fn get_from(&self, place: &Place, key: &K) -> Option<&DynamicProperty<V>> {
        let table = match self.0.as_deref()? {
            Storage::One { pair: (k, v), .. } => return (k == key).then_some(v),
            Storage::Many(table) => &table.table,
        };
        if let Some((k, v)) = table.get_bucket(place.0.get() as usize)
            && k == key
        {
            return Some(v);
        }

        let index = table.find_bucket_index(hash_key(key), |(k, _)| k == key)?;
        place.0.set(index as u32);
        table.get_bucket(index).map(|(_, v)| v)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &DynamicProperty<V>)> {
        let (one, many) = match self.0.as_deref() {
            None => (None, None),
            Some(Storage::One { pair, .. }) => (Some(pair), None),
            Some(Storage::Many(table)) => (None, Some(&table.table)),
        };
        one.into_iter()
            .chain(many.into_iter().flatten())
            .map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(k, _)| k)
    }

    pub fn len(&self) -> usize {
        match self.0.as_deref() {
            None => 0,
            Some(Storage::One { .. }) => 1,
            Some(Storage::Many(table)) => table.table.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn insert(&mut self, key: K, new_value: V) {
        match self.0.as_deref_mut() {
            None => {
                self.0 = Some(Box::new(Storage::One {
                    pair: (
                        key,
                        DynamicProperty {
                            value: new_value,
                            enumerable: true,
                        },
                    ),
                    enumerating: Cell::new(false),
                }));
                return;
            }
            Some(Storage::One { pair: (k, v), .. }) if *k == key => {
                v.value = new_value;
                return;
            }
            _ => {}
        }
        let hash = hash_key(&key);

        match self
            .table_mut()
            .entry(hash, |(k, _)| *k == key, |(k, _)| hash_key(k))
        {
            Entry::Occupied(mut occupied) => {
                // NOTE: When inserting a new value into an already-occupied entry,
                // the value of the `enumerable` field isn't reset to `true`
                occupied.get_mut().1.value = new_value;
            }
            Entry::Vacant(vacant) => {
                vacant.insert((
                    key,
                    DynamicProperty {
                        value: new_value,
                        enumerable: true,
                    },
                ));
            }
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<DynamicProperty<V>> {
        if let Storage::One { pair, enumerating } = self.0.as_deref()? {
            if &pair.0 != key {
                return None;
            }
            if !enumerating.get() {
                let Storage::One { pair, .. } = *self.0.take().unwrap() else {
                    unreachable!()
                };
                return Some(pair.1);
            }
        }
        let table = self.table_mut();

        match table.find_entry(hash_key(key), |(k, _)| k == key) {
            Ok(occupied) => Some(occupied.remove().0.1),
            Err(_) => None,
        }
    }

    /// Removes all properties whose keys aren't accepted.
    pub fn retain_keys(&mut self, mut is_kept: impl FnMut(&K) -> bool) {
        match self.0.as_deref_mut() {
            Some(Storage::One { pair, enumerating }) => {
                if is_kept(&pair.0) {
                    return;
                }
                if enumerating.get() {
                    self.table_mut().clear();
                } else {
                    self.0 = None;
                }
            }
            Some(Storage::Many(table)) => table.table.retain(|(k, _)| is_kept(k)),
            None => {}
        }
    }

    pub fn next(&self, index: usize) -> Option<usize> {
        match self.0.as_deref()? {
            Storage::One { pair, enumerating } => {
                if index != 1 || !enumerating.get() {
                    enumerating.set(index <= 1 && pair.1.enumerable);
                }
                (index == 0 && enumerating.get()).then_some(1)
            }
            Storage::Many(table) => table.next(index),
        }
    }

    pub fn pair_at(&self, index: usize) -> Option<&(K, DynamicProperty<V>)> {
        match self.0.as_deref()? {
            Storage::One { pair, enumerating } => ((index <= 1 && pair.1.enumerable)
                || (index == 1 && enumerating.get()))
            .then_some(pair),
            Storage::Many(table) => table.pair_at(index),
        }
    }

    pub fn key_at(&self, index: usize) -> Option<&K> {
        self.pair_at(index).map(|(k, _)| k)
    }

    pub fn value_at(&self, index: usize) -> Option<&V> {
        self.pair_at(index).map(|(_, p)| &p.value)
    }

    pub fn set_enumerable(&mut self, key: &K, enumerable: bool) {
        let pair = match self.0.as_deref_mut() {
            Some(Storage::One { pair, .. }) => (&pair.0 == key).then_some(pair),
            Some(Storage::Many(table)) => table.table.find_mut(hash_key(key), |(k, _)| k == key),
            None => None,
        };
        if let Some((_, prop)) = pair {
            prop.enumerable = enumerable;
        }
    }
}

impl<K, V> Table<K, V> {
    /// Gets the bucket index from the current public index.
    /// Returns `None` if the index is out of bounds.
    fn public_to_real_index(&self, index: usize) -> Option<usize> {
        let mut count = 0;
        let num_buckets = self.table.num_buckets();

        for i in 0..num_buckets {
            if let Some((_, v)) = self.table.get_bucket(i)
                && v.enumerable
            {
                count += 1;

                if count >= index {
                    return Some(i);
                }
            }
        }

        None
    }

    // NOTE: Per the docs on `HashTable::find_bucket_index`, bucket indices are
    // "only meaningful as long as the table is not resized and no entries are
    // added or removed". The current implementation uses tombstones and never
    // moves elements, so indices of other entries are preserved on removal in
    // practice, but this is not a guaranteed API contract and should not be
    // relied on long-term.
    // https://docs.rs/hashbrown/0.16.1/hashbrown/struct.HashTable.html#method.find_bucket_index
    fn next(&self, index: usize) -> Option<usize> {
        // Start iteration from the beginning
        if index == 0 {
            if let Some(real) = self.public_to_real_index(1) {
                self.real_index.set(real);
                self.public_index.set(1);
                return Some(1);
            } else {
                self.public_index.set(0);
                self.real_index.set(0);
                return None;
            }
        }
        // If the public index is zero than this is the first time this is being enumerated,
        // if index != self.public_index, then we are enumerating twice OR we mutated while enumerating.
        //
        // Regardless of the reason, we just need to sync the supplied index to the real index.
        if self.public_index.get() == 0 || index != self.public_index.get() {
            if let Some(real) = self.public_to_real_index(index) {
                // Pick up where we left off in the iteration
                // See https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/avmplusHashtable.cpp#L395
                self.real_index.set(real);
                self.public_index.set(index);
            } else {
                self.public_index.set(0);
                self.real_index.set(0);
                return None;
            }
        }

        let real = self.real_index.get() + 1;
        let num_buckets = self.table.num_buckets();

        if !self.table.is_empty() && real < num_buckets {
            for i in real..num_buckets {
                if let Some((_, v)) = self.table.get_bucket(i)
                    && v.enumerable
                {
                    self.real_index.set(i);
                    self.public_index.set(self.public_index.get() + 1);
                    return Some(self.public_index.get());
                }
            }
        }

        None
    }

    fn pair_at(&self, index: usize) -> Option<&(K, DynamicProperty<V>)> {
        let real_index = if self.public_index.get() == 0 || self.public_index.get() != index {
            self.public_to_real_index(index)?
        } else {
            self.real_index.get()
        };

        self.table.get_bucket(real_index)
    }
}

#[cfg(test)]
mod tests {

    use super::{DynamicMap, Place, Storage};

    #[test]
    fn one_property_does_not_need_buckets() {
        let mut map = DynamicMap::new();
        map.reserve(1);
        map.insert(2u32, 8);
        map.set_enumerable(&2, false);
        map.insert(2, 9);
        assert!(matches!(map.0.as_deref(), Some(Storage::One { .. })));
        assert_eq!(map.len(), 1);
        assert_eq!(map.next(0), None);
        assert_eq!(map.keys().copied().collect::<Vec<_>>(), [2]);
        let place = Place::default();
        assert_eq!(map.get_from(&place, &2).unwrap().value, 9);
        assert!(map.get_from(&place, &3).is_none());
        assert!(map.remove(&3).is_none());
        let mut copy = map.clone();
        assert!(!copy.remove(&2).unwrap().enumerable);
        assert!(copy.is_empty());
        map.retain_keys(|k| *k == 2);
        assert!(map.contains_key(&2));
        map.retain_keys(|_| false);
        assert!(map.is_empty());
    }

    #[test]
    fn promotion_preserves_enumeration() {
        // Compare with a table that had buckets from the start. Include collisions, insertions
        // before the cursor, hiding the current property and removing it during a loop.
        for first in 0u32..8 {
            for second in 0u32..8 {
                for change in 0..4 {
                    let mut compact = DynamicMap::new();
                    let mut full = DynamicMap::new();
                    full.reserve(3);
                    for map in [&mut compact, &mut full] {
                        map.insert(first, 1);
                        assert_eq!(map.next(0), Some(1));
                        match change {
                            1 => map.set_enumerable(&first, false),
                            2 => assert_eq!(map.remove(&first).unwrap().value, 1),
                            3 => map.retain_keys(|_| false),
                            _ => {}
                        }
                        map.insert(second, 2);
                    }
                    for i in [1, 2, 0, 1, 2, 3] {
                        assert_eq!(compact.key_at(i), full.key_at(i));
                        assert_eq!(compact.value_at(i), full.value_at(i));
                        assert_eq!(compact.next(i), full.next(i));
                    }
                    assert!(compact.keys().eq(full.keys()));
                }
            }
        }
    }

    #[test]
    fn test_dynamic_map() {
        let mut map: DynamicMap<&'static str, i32> = DynamicMap::new();
        map.insert("a", 0);
        map.insert("b", 0);
        map.insert("c", 0);
        map.insert("d", 0);
        let mut current = 0;
        while let Some(next) = map.next(current) {
            if current == 2 {
                map.insert("e", 0);
                map.insert("f", 0);
            }
            println!("{}", map.key_at(current).unwrap());
            current = next;
        }
        println!("next");
        current = 0;
        while let Some(next) = map.next(current) {
            println!("{}", map.key_at(current).unwrap());
            current = next;
        }
    }
}
