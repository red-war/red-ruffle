use super::avm_string::AvmString;
use super::common::CommonStrings;
use super::repr::AvmStringRepr;

use core::fmt;
use gc_arena::collect::Trace;
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, GcWeak, Mutation};
use hashbrown::HashTable;
use ruffle_wstr::{WStr, WString};
use std::borrow::Borrow;
use std::cell::RefCell;
use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::Deref;

// An interned `AvmString`, with fast by-pointer equality and hashing.
#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct AvmAtom<'gc>(pub(super) Gc<'gc, AvmStringRepr<'gc>>);

impl PartialEq for AvmAtom<'_> {
    fn eq(&self, other: &Self) -> bool {
        Gc::ptr_eq(self.0, other.0)
    }
}

impl Eq for AvmAtom<'_> {}

impl Hash for AvmAtom<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Gc::as_ptr(self.0).hash(state);
    }
}

impl fmt::Debug for AvmAtom<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_wstr(), f)
    }
}

impl fmt::Display for AvmAtom<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_wstr(), f)
    }
}

impl AvmAtom<'_> {
    pub fn as_wstr(&self) -> &WStr {
        &self.0
    }
}

/// How many characters a short string can have, and how many of these strings to remember.
const MAX_SHORT_LEN: usize = 8;
const SHORT_STRINGS: usize = 1024;

/// What a short string consists of.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Characters {
    units: [u64; 2],
    len: usize,
}

impl Characters {
    fn new(s: &WStr) -> Self {
        let mut units = [0; 2];
        for (i, unit) in s.iter().enumerate() {
            units[i / 4] |= u64::from(unit) << (i % 4 * 16);
        }
        Self {
            units,
            len: s.len(),
        }
    }

    /// The place to remember the string at.
    fn slot(&self) -> usize {
        let mixed = self.units[0] ^ self.units[1].rotate_left(32) ^ self.len as u64;
        let hash = mixed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (hash >> (u64::BITS - SHORT_STRINGS.ilog2())) as usize
    }
}

#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
struct ShortString<'gc> {
    #[collect(require_static)]
    characters: Characters,
    string: AvmString<'gc>,
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct AvmStringInterner<'gc> {
    interned: WeakSet<'gc, AvmStringRepr<'gc>>,

    /// Strings used across both AVMs and in core code.
    pub(super) common: CommonStrings<'gc>,

    /// The last short strings. Movies can split a lot of lines with the same few numbers in most of
    /// them, and then have millions of parts at once.
    short: Gc<'gc, Box<[Lock<Option<ShortString<'gc>>>]>>,

    /// Repeated full-range substrings can share a view, but shouldn't keep its source alive.
    last_full: Gc<'gc, Lock<Option<GcWeak<'gc, AvmStringRepr<'gc>>>>>,
}

impl<'gc> AvmStringInterner<'gc> {
    pub fn new(mc: &Mutation<'gc>) -> Self {
        let mut interned = WeakSet::default();

        let common = CommonStrings::new(
            // We can't use `Self::intern_static` because we don't have a Self yet.
            #[inline(never)]
            |s: &'static [u8]| {
                let wstr = WStr::from_units(s);
                let repr = AvmStringRepr::from_raw_static(wstr, true);
                AvmAtom(interned.insert_fresh_no_hash(mc, Gc::new(mc, repr)))
            },
        );

        let short = std::iter::repeat_n(Lock::new(None), SHORT_STRINGS).collect();
        Self {
            interned,
            common,
            short: Gc::new(mc, short),
            last_full: Gc::new(mc, Lock::new(None)),
        }
    }

    /// The string returned by `f` should be interned, and equivalent to `s`.
    pub(super) fn intern_inner<S, F>(&mut self, mc: &Mutation<'gc>, s: S, f: F) -> AvmAtom<'gc>
    where
        S: Deref<Target = WStr>,
        F: FnOnce(S) -> Gc<'gc, AvmStringRepr<'gc>>,
    {
        match self.interned.entry(mc, s.deref()) {
            Entry::Occupied(occupied) => AvmAtom(occupied.get()),
            Entry::Vacant(vacant) => AvmAtom(vacant.insert(mc, f(s))),
        }
    }

    #[must_use]
    pub(super) fn get(&mut self, mc: &Mutation<'gc>, s: &WStr) -> Option<AvmAtom<'gc>> {
        match self.interned.entry(mc, s) {
            Entry::Occupied(occupied) => Some(AvmAtom(occupied.get())),
            Entry::Vacant(_) => None,
        }
    }

    #[must_use]
    pub(super) fn substring(
        &self,
        mc: &Mutation<'gc>,
        s: AvmString<'gc>,
        start_index: usize,
        end_index: usize,
    ) -> AvmString<'gc> {
        // It's assumed that start<=end. This is tested later via a range check.
        if start_index == end_index {
            self.common.str_.into() // this is the empty string
        } else if end_index == start_index + 1
            && let Some(c) = s.get(start_index)
            && let Some(s) = self.common.ascii_chars.get(c as usize)
        {
            (*s).into()
        } else if start_index == 0 && end_index == s.len() {
            self.full_view(mc, s)
        } else {
            AvmString::substring(mc, s, start_index, end_index)
        }
    }

    /// Even a full substring must be dependent. If this is already a view, reuse it.
    #[inline(never)]
    fn full_view(&self, mc: &Mutation<'gc>, s: AvmString<'gc>) -> AvmString<'gc> {
        if s.is_dependent() {
            return s;
        }
        let source = s.to_fully_owned(mc);
        if let Some(view) = self.last_full.get().and_then(|weak| weak.upgrade(mc))
            && view.owner().is_some_and(|owner| Gc::ptr_eq(owner, source))
        {
            return view.into();
        }
        let view = Gc::new(mc, AvmStringRepr::new_dependent(source, 0, s.len()));
        self.last_full.unlock(mc).set(Some(Gc::downgrade(view)));
        view.into()
    }

    /// Like `substring`, but tends to return the same string again if it's short. This is meant for
    /// when there can be a lot of them.
    #[must_use]
    pub(super) fn shared_substring(
        &self,
        mc: &Mutation<'gc>,
        s: AvmString<'gc>,
        start_index: usize,
        end_index: usize,
    ) -> AvmString<'gc> {
        // Most of those with a single character always are the same
        if (2..=MAX_SHORT_LEN).contains(&end_index.saturating_sub(start_index)) {
            self.short_string(mc, &s[start_index..end_index])
        } else {
            self.substring(mc, s, start_index, end_index)
        }
    }

    /// Returns a string with the same characters. It can't have more than `MAX_SHORT_LEN`.
    #[must_use]
    pub(super) fn short_string(&self, mc: &Mutation<'gc>, s: &WStr) -> AvmString<'gc> {
        let characters = Characters::new(s);
        let slot = characters.slot();
        if let Some(short) = self.short[slot].get()
            && short.characters == characters
        {
            return short.string;
        }

        // This isn't a dependent string, which would keep all of the other one in memory
        let string = AvmString::new(mc, s.iter().collect::<WString>());
        Gc::write(mc, self.short).as_deref()[slot]
            .unlock()
            .set(Some(ShortString { characters, string }));
        string
    }
}

/// A set holding weakly to its elements.
///
/// Stale entries get regularly cleaned up in response to memory pressure:
/// - in the tracing phase of each GC cycle;
/// - upon insertion when the set is at capacity.
#[derive(Default)]
struct WeakSet<'gc, T: 'gc> {
    // Note that `GcWeak<T>` does not implement `Hash`, so `HashTable`
    // is used for lookups and insertions with explicit hashing.
    // The `RefCell` is only used to get mutable access in `Collect::trace`
    table: RefCell<HashTable<GcWeak<'gc, T>>>,
    hasher: fnv::FnvBuildHasher,
}

enum Entry<'a, 'gc, T: 'gc> {
    Occupied(OccupiedEntry<'gc, T>),
    Vacant(VacantEntry<'a, 'gc, T>),
}

struct OccupiedEntry<'gc, T: 'gc>(Gc<'gc, T>);

impl<'gc, T: 'gc> OccupiedEntry<'gc, T> {
    fn get(&self) -> Gc<'gc, T> {
        self.0
    }
}

struct VacantEntry<'a, 'gc, T: 'gc> {
    set: &'a mut WeakSet<'gc, T>,
    hash: u64,
}

impl<'gc, T: Hash + 'gc> VacantEntry<'_, 'gc, T> {
    fn insert(self, mc: &Mutation<'gc>, key: Gc<'gc, T>) -> Gc<'gc, T> {
        self.set.insert_fresh(mc, self.hash, key)
    }
}

impl<'gc, T: Hash + 'gc> WeakSet<'gc, T> {
    fn hash<K: Hash + ?Sized>(build_hasher: &impl BuildHasher, key: &K) -> u64 {
        build_hasher.hash_one(key)
    }

    fn weak_hasher<'a>(
        hasher: &'a fnv::FnvBuildHasher,
        mc: &'a Mutation<'gc>,
    ) -> impl Fn(&GcWeak<'gc, T>) -> u64 + 'a {
        move |w| match w.upgrade(mc) {
            Some(strong) => Self::hash(hasher, &*strong),
            None => 0,
        }
    }

    fn entry<Q>(&mut self, mc: &Mutation<'gc>, key: &Q) -> Entry<'_, 'gc, T>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let hash = Self::hash(&self.hasher, key);
        let table = self.table.get_mut();

        loop {
            match table.find_entry(hash, |weak| {
                weak.upgrade(mc).is_none_or(|s| (*s).borrow() == key)
            }) {
                Ok(occupied) => {
                    if let Some(strong) = occupied.get().upgrade(mc) {
                        return Entry::Occupied(OccupiedEntry(strong));
                    } else {
                        occupied.remove();
                    }
                }
                Err(_) => return Entry::Vacant(VacantEntry { set: self, hash }),
            }
        }
    }

    /// Inserts a new key in the set.
    /// The key must not already exist.
    fn insert_fresh_no_hash(&mut self, mc: &Mutation<'gc>, key: Gc<'gc, T>) -> Gc<'gc, T> {
        let hash = Self::hash(&self.hasher, &key);

        self.insert_fresh(mc, hash, key)
    }

    /// Inserts a new key in the set.
    /// The key must not already exist, and `hash` must be its hash.
    fn insert_fresh(&mut self, mc: &Mutation<'gc>, hash: u64, key: Gc<'gc, T>) -> Gc<'gc, T> {
        let weak = Gc::downgrade(key);

        let table = self.table.get_mut();

        if table.len() >= table.capacity() {
            self.prune_and_grow(mc);
        }

        self.table
            .get_mut()
            .insert_unique(hash, weak, Self::weak_hasher(&self.hasher, mc));

        key
    }

    /// Prune stale entries and/or resize the table to ensure at least one extra entry can be added.
    #[cold]
    fn prune_and_grow(&mut self, mc: &Mutation<'gc>) {
        let table = self.table.get_mut();

        // We *really* don't want to reallocate, so try to prune dead references first.
        let all = table.len();
        table.retain(|weak| weak.upgrade(mc).is_some());
        let remaining = table.len();

        // Only reallocate if few entries were pruned.
        if remaining >= all / 2 {
            let extra = all - remaining + 1;
            table.reserve(extra, Self::weak_hasher(&self.hasher, mc));
        }
    }
}

unsafe impl<'gc, T> Collect<'gc> for WeakSet<'gc, T> {
    fn trace<C: Trace<'gc>>(&self, cc: &mut C) {
        // Prune entries known to be dead.
        // Safe, as we never pick up new GC pointers from outside this allocation.
        let mut table = self.table.borrow_mut();
        table.retain(|weak| {
            let keep = !weak.is_dropped();
            if keep {
                cc.trace(weak);
            }
            keep
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avm_string::StringContext;

    fn is_shared<'gc>(a: AvmString<'gc>, b: AvmString<'gc>) -> bool {
        assert_eq!(a, b);
        AvmString::ptr_eq(&a, &b)
    }

    #[test]
    fn full_ranges_share_dependent_views() {
        gc_arena::arena::rootless_mutate(|mc| {
            let interner = Box::leak(Box::new(AvmStringInterner::new(mc)));
            let context = StringContext::from_parts(mc, interner);
            for text in ["no delimiter here", "完整的中文字符串也不用再分配"] {
                let s = AvmString::new_utf8(mc, text);
                let part = context.substring(s, 1..s.len());
                assert!(part.is_dependent());
                for source in [s, part] {
                    let view = context.substring(source, 0..source.len());
                    assert_eq!(view, source);
                    assert!(view.is_dependent());
                    assert!(is_shared(view, context.substring(source, 0..source.len())));
                    let mut pieces = source.split_dependent(&context, b',');
                    assert!(is_shared(view, pieces.next().unwrap()));
                    assert!(pieces.next().is_none());
                }
                assert!(is_shared(context.empty(), context.substring(s, 1..1)));
            }
        });
    }

    #[test]
    fn shares_short_strings() {
        gc_arena::arena::rootless_mutate(|mc| {
            // The interner has to be borrowed for as long as anything else in the arena
            let interner = Box::leak(Box::new(AvmStringInterner::new(mc)));
            let context = StringContext::from_parts(mc, interner);
            let new = |s: &str| AvmString::new_utf8(mc, s);
            let part = |s: &str, range| context.shared_substring(new(s), range);

            let line = new("12,345,,7,\u{4e00}\u{4e8c},12345678,123456789,12");
            let parts: Vec<_> = line.split_dependent(&context, b',').collect();
            let expected = [
                "12",
                "345",
                "",
                "7",
                "\u{4e00}\u{4e8c}",
                "12345678",
                "123456789",
                "12",
            ];
            assert_eq!(parts, expected.map(new));
            assert!(is_shared(parts[0], parts[7]));
            assert!(
                parts
                    .iter()
                    .all(|part| part.is_dependent() == (part.len() == 9))
            );

            // It makes no difference which string they are from, or how that is stored
            assert!(is_shared(parts[1], part("12345", 2..5)));
            assert!(is_shared(parts[4], part("\u{4e00}\u{4e8c}", 0..2)));
            assert!(!is_shared(parts[6], part("123456789", 0..9)));
            assert!(is_shared(
                context.make_char(0x4e00),
                context.make_char(0x4e00)
            ));
            assert_eq!(context.make_char(0xe9), new("\u{e9}"));

            // Neither zeros nor the order of the characters get lost
            let odd = [
                "a\0", "\0a", "\0\0", "\0", "ab", "ba", "aaaabbbb", "bbbbaaaa",
            ];
            for s in odd.into_iter().chain(odd) {
                assert_eq!(part(s, 0..s.len()), new(s));
            }
        });
    }
}
