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
pub struct DynamicMap<K, V>(Option<Box<Table<K, V>>>);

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
        let table = self.0.get_or_insert_with(|| {
            Box::new(Table {
                table: HashTable::new(),
                public_index: Cell::new(0),
                real_index: Cell::new(0),
            })
        });
        &mut table.table
    }

    /// Makes sure that the given number of properties can be added without another allocation.
    pub fn reserve(&mut self, additional: usize) {
        self.table_mut().reserve(additional, |(k, _)| hash_key(k));
    }

    pub fn get(&self, key: &K) -> Option<&DynamicProperty<V>> {
        let table = &self.0.as_ref()?.table;

        table.find(hash_key(key), |(k, _)| k == key).map(|(_, v)| v)
    }

    /// Like `get`, but first looks where another map had this key. Those that have been filled in the
    /// same way have it at the same place, so there's often no need to search for it.
    #[inline]
    pub fn get_from(&self, place: &Place, key: &K) -> Option<&DynamicProperty<V>> {
        let table = &self.0.as_ref()?.table;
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
        let table = self.0.iter().flat_map(|table| &table.table);
        table.map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(k, _)| k)
    }

    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |table| table.table.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn insert(&mut self, key: K, new_value: V) {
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
        let table = &mut self.0.as_mut()?.table;

        match table.find_entry(hash_key(key), |(k, _)| k == key) {
            Ok(occupied) => Some(occupied.remove().0.1),
            Err(_) => None,
        }
    }

    /// Removes all properties whose keys aren't accepted.
    pub fn retain_keys(&mut self, mut is_kept: impl FnMut(&K) -> bool) {
        if let Some(table) = &mut self.0 {
            table.table.retain(|(k, _)| is_kept(k));
        }
    }

    pub fn next(&self, index: usize) -> Option<usize> {
        self.0.as_ref()?.next(index)
    }

    pub fn pair_at(&self, index: usize) -> Option<&(K, DynamicProperty<V>)> {
        self.0.as_ref()?.pair_at(index)
    }

    pub fn key_at(&self, index: usize) -> Option<&K> {
        self.pair_at(index).map(|(k, _)| k)
    }

    pub fn value_at(&self, index: usize) -> Option<&V> {
        self.pair_at(index).map(|(_, p)| &p.value)
    }

    pub fn set_enumerable(&mut self, key: &K, enumerable: bool) {
        if let Some(table) = &mut self.0
            && let Some((_, prop)) = table.table.find_mut(hash_key(key), |(k, _)| k == key)
        {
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

    use super::DynamicMap;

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
