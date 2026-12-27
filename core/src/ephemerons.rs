//! Maps whose entries go away together with their keys
//!
//! Some things belong to an object, but can't be stored in it, such as the library of a movie. With
//! any other map, they would stay forever if they refer back to that object in some way. That
//! means that a movie would never go away again once it has been loaded.
//!
//! The garbage collector doesn't know about such maps. So [`EphemeronMap`] only shows it the entries
//! that are known to be needed, and [`Arena`] has a look at the others once everything else that's
//! in use has been found. If the key of an entry is among that, the entry is needed as well. That may
//! lead to more objects that are in use, so this goes on until there's nothing new. What remains is
//! removed right before the collector frees the keys.

use gc_arena::arena::{CollectionPhase, Root};
use gc_arena::collect::Trace;
use gc_arena::metrics::{Metrics, Pacing};
use gc_arena::{Collect, Finalization, Mutation, Rootable};
use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;

/// An object that can be the key of something in an [`EphemeronMap`].
pub trait Key<'gc>: Copy + Eq + Hash {
    /// Whether the garbage collector hasn't found anything that refers to this.
    fn is_dead(self, fc: &Finalization<'gc>) -> bool;
}

pub struct EphemeronMap<K, V>(HashMap<K, Entry<V>>);

struct Entry<V> {
    value: V,

    /// Whether the key has turned out to be in use during the current collection.
    is_needed: Cell<bool>,
}

// SAFETY: There can be pointers here that aren't traced, but only until `Arena` has seen to it that
// all entries whose keys are in use are. It removes the other ones before anything is freed.
unsafe impl<'gc, K: Collect<'gc>, V: Collect<'gc>> Collect<'gc> for EphemeronMap<K, V> {
    fn trace<T: Trace<'gc>>(&self, cc: &mut T) {
        for (key, entry) in &self.0 {
            if entry.is_needed.get() {
                cc.trace(key);
                cc.trace(&entry.value);
            }
        }
    }
}

impl<K, V> Default for EphemeronMap<K, V> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<'gc, K: Key<'gc>, V> EphemeronMap<K, V> {
    pub fn get(&self, key: K) -> Option<&V> {
        self.0.get(&key).map(|entry| &entry.value)
    }

    pub fn get_or_insert_with(&mut self, key: K, value: impl FnOnce() -> V) -> &mut V {
        let entry = self.0.entry(key).or_insert_with(|| Entry {
            value: value(),
            is_needed: Cell::new(false),
        });
        &mut entry.value
    }

    pub fn keys(&self) -> impl Iterator<Item = K> {
        self.0.keys().copied()
    }

    /// Has the collector see the entries whose keys are in use. Returns whether there are any new ones.
    fn show_needed(&self, fc: &Finalization<'gc>) -> bool {
        let mut has_new = false;
        for (key, entry) in &self.0 {
            if !entry.is_needed.get() && !key.is_dead(fc) {
                entry.is_needed.set(true);
                has_new = true;
            }
        }
        has_new
    }

    /// Removes the entries whose keys aren't in use. Nothing is known about the others for the next
    /// collection.
    fn remove_unneeded(&mut self) {
        self.0.retain(|_, entry| entry.is_needed.replace(false));
    }
}

/// What to do with all the maps of an arena.
pub trait Visitor<'gc> {
    fn visit<K: Key<'gc>, V>(&mut self, map: &mut EphemeronMap<K, V>);
}

/// The root of an [`Arena`].
pub trait HasEphemerons<'gc> {
    /// Has to visit every map that there is. This also has to mark what contains them as changed.
    fn visit_ephemerons(&self, mc: &Mutation<'gc>, visitor: &mut impl Visitor<'gc>);
}

struct ShowNeeded<'a, 'gc> {
    fc: &'a Finalization<'gc>,
    has_new: bool,
}

impl<'gc> Visitor<'gc> for ShowNeeded<'_, 'gc> {
    fn visit<K: Key<'gc>, V>(&mut self, map: &mut EphemeronMap<K, V>) {
        self.has_new |= map.show_needed(self.fc);
    }
}

struct RemoveUnneeded;

impl<'gc> Visitor<'gc> for RemoveUnneeded {
    fn visit<K: Key<'gc>, V>(&mut self, map: &mut EphemeronMap<K, V>) {
        map.remove_unneeded();
    }
}

/// A `gc_arena::Arena` that can have [`EphemeronMap`]s in it. Their safety relies on there being no
/// other way to collect garbage than the ones here.
pub struct Arena<R: for<'gc> Rootable<'gc>> {
    pacing: Pacing,
    arena: gc_arena::Arena<R>,
}

impl<R> Arena<R>
where
    R: for<'gc> Rootable<'gc>,
    for<'gc> Root<'gc, R>: Collect<'gc> + HasEphemerons<'gc> + Sized,
{
    pub fn new(
        pacing: Pacing,
        f: impl for<'gc> FnOnce(&'gc Mutation<'gc>) -> Root<'gc, R>,
    ) -> Self {
        let arena = gc_arena::Arena::new(f);
        arena.metrics().set_pacing(pacing);
        Self { pacing, arena }
    }

    /// This matters from the next collection on.
    pub fn set_pacing(&mut self, pacing: Pacing) {
        self.pacing = pacing;
        self.arena.metrics().set_pacing(pacing);
    }

    pub fn mutate<F, T>(&self, f: F) -> T
    where
        F: for<'gc> FnOnce(&'gc Mutation<'gc>, &'gc Root<'gc, R>) -> T,
    {
        self.arena.mutate(f)
    }

    pub fn metrics(&self) -> &Metrics {
        self.arena.metrics()
    }

    pub fn collection_phase(&self) -> CollectionPhase {
        self.arena.collection_phase()
    }

    /// Goes on with the garbage collection as far as that's due, but at most until it's complete.
    pub fn collect_debt(&mut self) {
        let is_new = self.collection_phase() == CollectionPhase::Sleeping;
        while self.collection_phase() != CollectionPhase::Sweeping {
            let Some(marked) = self.arena.mark_debt() else {
                return;
            };
            if !marked.finalize(|fc, root| Self::show_needed(fc, root)) {
                self.start_sweeping();
            }
        }
        self.arena.cycle_debt();
        if is_new {
            self.clear_debt_if_complete();
        }
    }

    /// Completes the current garbage collection, or a new one if there isn't any.
    pub fn finish_cycle(&mut self) {
        let is_new = self.collection_phase() == CollectionPhase::Sleeping;
        while let Some(marked) = self.arena.finish_marking() {
            if !marked.finalize(|fc, root| Self::show_needed(fc, root)) {
                self.start_sweeping();
            }
        }
        self.arena.finish_cycle();
        if is_new {
            self.clear_debt_if_complete();
        }
    }

    /// Has the next collection start no earlier than it has to. This is what `gc_arena` does after
    /// a complete collection at once, but it doesn't notice if that has been done in several steps.
    /// They would go on and on otherwise once a lot of objects have been made.
    fn clear_debt_if_complete(&self) {
        if self.collection_phase() != CollectionPhase::Sleeping {
            return;
        }

        let metrics = self.metrics();
        let objects = metrics.total_gc_count() as f64;
        let sleep = (objects * self.pacing.sleep_factor).max(self.pacing.min_sleep as f64);
        // Only what goes beyond this can be seen
        metrics.adjust_debt(sleep);
        metrics.adjust_debt(-metrics.allocation_debt() - sleep);
    }

    fn show_needed<'gc>(fc: &Finalization<'gc>, root: &Root<'gc, R>) -> bool {
        let mut visitor = ShowNeeded { fc, has_new: false };
        root.visit_ephemerons(fc, &mut visitor);
        visitor.has_new
    }

    /// To be called once the collector has seen everything that's in use.
    fn start_sweeping(&mut self) {
        self.arena
            .mutate(|mc, root| root.visit_ephemerons(mc, &mut RemoveUnneeded));
        // All that's left to see are the changes to the maps
        let marked = self.arena.finish_marking();
        marked.expect("nothing is swept yet").start_sweeping();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gc_arena::lock::GcRefLock;
    use gc_arena::{Gc, GcWeak, Rootable};
    use std::rc::Rc;

    #[derive(Clone, Copy, Collect)]
    #[collect(no_drop)]
    struct Object<'gc>(Gc<'gc, u32>);

    impl PartialEq for Object<'_> {
        fn eq(&self, other: &Self) -> bool {
            Gc::ptr_eq(self.0, other.0)
        }
    }

    impl Eq for Object<'_> {}

    impl Hash for Object<'_> {
        fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
            Gc::as_ptr(self.0).hash(state);
        }
    }

    impl<'gc> Key<'gc> for Object<'gc> {
        fn is_dead(self, fc: &Finalization<'gc>) -> bool {
            Gc::is_dead(fc, self.0)
        }
    }

    /// Belongs to an object, and refers to some others.
    #[derive(Collect)]
    #[collect(no_drop)]
    struct Note<'gc> {
        objects: Vec<Object<'gc>>,
        content: Gc<'gc, Content>,
    }

    #[derive(Collect)]
    #[collect(require_static)]
    struct Content(u32, #[allow(dead_code)] Rc<()>);

    #[derive(Collect)]
    #[collect(no_drop)]
    struct Data<'gc> {
        used: Vec<Object<'gc>>,
        notes: EphemeronMap<Object<'gc>, Note<'gc>>,
        later_notes: EphemeronMap<Object<'gc>, Object<'gc>>,
        all: Vec<GcWeak<'gc, u32>>,
    }

    #[derive(Collect)]
    #[collect(no_drop)]
    struct TestRoot<'gc>(GcRefLock<'gc, Data<'gc>>);

    impl<'gc> HasEphemerons<'gc> for TestRoot<'gc> {
        fn visit_ephemerons(&self, mc: &Mutation<'gc>, visitor: &mut impl Visitor<'gc>) {
            let data = &mut *self.0.borrow_mut(mc);
            visitor.visit(&mut data.notes);
            visitor.visit(&mut data.later_notes);
        }
    }

    type TestArena = Arena<Rootable![TestRoot<'_>]>;

    /// Makes an arena with this many objects, where each one has a note that refers to itself and to
    /// the next one. Only the first one is in use.
    fn arena(count: u32, contents: &Rc<()>) -> TestArena {
        TestArena::new(Pacing::DEFAULT, |mc| {
            let objects: Vec<_> = (0..count).map(|i| Object(Gc::new(mc, i))).collect();
            let mut notes = EphemeronMap::default();
            for (i, object) in objects.iter().enumerate() {
                notes.get_or_insert_with(*object, || Note {
                    objects: objects[i..].iter().take(2).copied().collect(),
                    content: Gc::new(mc, Content(i as u32, contents.clone())),
                });
            }
            TestRoot(Gc::new(
                mc,
                gc_arena::lock::RefLock::new(Data {
                    used: objects[..1].to_vec(),
                    notes,
                    later_notes: EphemeronMap::default(),
                    all: objects.iter().map(|o| Gc::downgrade(o.0)).collect(),
                }),
            ))
        })
    }

    /// Checks that everything that can be reached is still intact, and returns which objects those are.
    fn reachable(arena: &TestArena) -> Vec<u32> {
        arena.mutate(|mc, root| {
            let data = root.0.borrow();
            let mut found: Vec<Object<'_>> = data.used.clone();
            let mut next = 0;
            while let Some(object) = found.get(next).copied() {
                next += 1;
                let mut others = Vec::new();
                if let Some(note) = data.notes.get(object) {
                    assert_eq!(note.content.0, *object.0);
                    others.extend(&note.objects);
                }
                others.extend(data.later_notes.get(object));
                for other in others {
                    if !found.contains(&other) {
                        found.push(other);
                    }
                }
            }
            let mut numbers: Vec<u32> = found.iter().map(|object| *object.0).collect();
            numbers.sort();
            let left = data.all.iter().filter(|o| o.upgrade(mc).is_some()).count();
            assert!(left >= numbers.len());
            numbers
        })
    }

    fn left(arena: &TestArena) -> usize {
        arena.mutate(|mc, root| {
            let data = root.0.borrow();
            data.all.iter().filter(|o| o.upgrade(mc).is_some()).count()
        })
    }

    #[test]
    fn entries_go_away_with_their_keys() {
        let contents = Rc::new(());
        let mut arena = arena(100, &contents);
        for _ in 0..3 {
            arena.finish_cycle();
            // Each of them is only in use because of the note of the one before it
            assert_eq!(reachable(&arena).len(), 100);
            assert_eq!((left(&arena), Rc::strong_count(&contents)), (100, 101));
        }

        // Now nothing refers to the first half any more, other than their own notes
        arena.mutate(|mc, root| {
            let mut data = root.0.borrow_mut(mc);
            let object = Object(data.all[50].upgrade(mc).unwrap());
            data.used = vec![object];
        });
        arena.finish_cycle();
        assert_eq!(reachable(&arena), (50..100).collect::<Vec<_>>());
        assert_eq!((left(&arena), Rc::strong_count(&contents)), (50, 51));

        arena.mutate(|mc, root| root.0.borrow_mut(mc).used.clear());
        arena.finish_cycle();
        assert_eq!((left(&arena), Rc::strong_count(&contents)), (0, 1));
    }

    #[test]
    fn changes_during_a_collection_count() {
        for steps_before in 0..60 {
            let contents = Rc::new(());
            let mut arena = arena(30, &contents);
            arena.finish_cycle();
            arena.mutate(|mc, root| {
                let mut data = root.0.borrow_mut(mc);
                data.used = vec![Object(data.all[20].upgrade(mc).unwrap())];
            });

            // Changes everything once the collection has come so far, whatever it's doing then
            let mut has_changed = false;
            for step in 0..400 {
                if step == steps_before {
                    arena.mutate(|mc, root| {
                        let mut data = root.0.borrow_mut(mc);
                        let last = data.all[29].upgrade(mc).map(Object).unwrap();
                        let new = Object(Gc::new(mc, 1000));
                        data.all.push(Gc::downgrade(new.0));
                        data.later_notes.get_or_insert_with(last, || new);
                        let newer = Object(Gc::new(mc, 1001));
                        data.all.push(Gc::downgrade(newer.0));
                        data.later_notes.get_or_insert_with(new, || newer);
                    });
                    has_changed = true;
                }
                arena.metrics().adjust_debt(1.0);
                arena.collect_debt();

                let numbers = reachable(&arena);
                assert!(numbers.starts_with(&[20, 21, 22, 23, 24, 25, 26, 27, 28, 29]));
                assert_eq!(numbers.len(), if has_changed { 12 } else { 10 });
            }
            arena.finish_cycle();
            arena.finish_cycle();
            assert_eq!((left(&arena), Rc::strong_count(&contents)), (12, 11));
        }
    }
    #[test]
    fn one_collection_is_enough_for_many_new_objects() {
        let make_objects = |arena: &TestArena, count| {
            arena.mutate(|mc, _| (0..count).for_each(|i| drop(Gc::new(mc, i))));
        };
        let mut arena = arena(100, &Rc::new(()));
        make_objects(&arena, 100_000);
        arena.collect_debt();
        assert_eq!(arena.collection_phase(), CollectionPhase::Sleeping);

        let mut steps = 0;
        while arena.collection_phase() == CollectionPhase::Sleeping {
            make_objects(&arena, 10);
            arena.collect_debt();
            steps += 1;
        }
        let min_sleep = Pacing::DEFAULT.min_sleep as u32;
        assert_eq!(steps, min_sleep / 10 + 1);
    }
}
