//! Keeping the results of methods
//!
//! Games tend to work out the same things over and over. In a battle, for example, every shot may
//! go through everything that both players own to add up their bonuses, even though none of that
//! changes until the battle is over.
//!
//! So when a method turns out to be a lot of work, it gets *watched* while it runs. If all it does
//! is to read things and to work out a result from them, that result is kept, and calling the
//! method again with the same receiver and arguments just returns it. The objects that have been
//! read from know which results rely on them, see [`Readers`], and drop these as soon as that part
//! of them changes.
//!
//! Scripts can't notice any of this, other than by how long things take:
//!
//!  * Only instructions and native functions that are known not to have any effect are allowed
//!    during a watch. Before anything else happens, the watch ends, and the method simply goes on
//!    without it. See `Activation::check_op` and `globals::effects`.
//!  * The objects that a method creates while it's being watched may be changed too, as nobody else
//!    can know about them yet.
//!  * Random numbers would make a result a matter of luck. Methods can still ask for them without
//!    their result depending on it, for example to disguise a value in memory. Such a method is
//!    *rehearsed* with several other numbers: only if it always goes the same way through its
//!    instructions, and always ends up with the same result, that result is kept.
//!  * Every now and then, a method is run in spite of there being a result, to check that it's right.
//!
//! Results refer to their receivers and arguments, and those could be all that's left of a battle
//! that is long over. That's why a result gets dropped once it hasn't been used for a while.
//!
//! The implementation is split between this module, which looks after the results, and
//! `activation::watch`, which looks after the methods while they run.

use crate::avm2::formula::results::{Candidates, OwnResults};
use crate::avm2::formula::table::{Columns, Row, Table};
use crate::avm2::globals::effects::Effect;
use crate::avm2::method::{Method, NativeMethodImpl};
use crate::avm2::object::{Object, TObject};
use crate::avm2::value::{Value, ValueKey};
use fnv::{FnvHashMap, FnvHasher};
use gc_arena::barrier::unlock;
use gc_arena::lock::{Lock, RefLock};
use gc_arena::{Collect, Gc, GcWeak, Mutation};
use hashbrown::HashTable;
use std::cell::Cell;
use std::hash::{Hash, Hasher};

/// The number of frames after which to look at how useful the results have been.
const FRAMES_PER_PERIOD: u32 = 200;

/// The most results to keep for one receiver of a method.
const MAX_RESULTS: usize = 1024;

/// The most receivers to keep results for.
const MAX_RECEIVERS: usize = 1024;

/// About how much longer methods take when they are being watched.
const COST_OF_WATCHING: u64 = 4;

/// How many times a method may be watched without that having been of any use.
const MAX_FRUITLESS_WATCHES: u64 = 100;

#[derive(Clone, Copy)]
pub struct MemoSettings {
    pub is_enabled: bool,

    /// How many calls of a method to look at to find out how much work it is.
    pub trial_calls: u32,

    /// How much work a method has to be for its results to be kept, see `Activation::work_done`.
    pub min_work: u64,

    /// Out of how many results that get used one is checked.
    pub check_interval: u32,

    /// For how many periods to leave a method alone when its results couldn't be kept.
    pub pause: u32,

    /// How many calls of a method, or elements of a loop, it takes to look for a formula that can be
    /// used instead, see `avm2::formula`.
    pub min_calls: u32,
    pub min_elements: u32,

    /// How many times a loop has to go through a list, and how many elements that must have, to keep
    /// what's known about these.
    pub min_passes: u32,
    pub min_length: u32,
}

impl Default for MemoSettings {
    fn default() -> Self {
        Self {
            is_enabled: true,
            trial_calls: 8,
            min_work: 12,
            check_interval: 512,
            pause: 1,
            min_calls: 100,
            min_elements: 200,
            min_passes: 6,
            min_length: 16,
        }
    }
}

/// A part of an object that can be read or changed by itself.
#[derive(Clone, Copy, PartialEq, Eq, Collect)]
#[collect(require_static)]
pub struct Part(u32);

impl Part {
    /// Everything that isn't stored in slots: dynamic properties, the elements of arrays and
    /// vectors, and the prototype.
    pub const CONTENTS: Self = Self(u32::MAX);

    pub fn slot(id: usize) -> Self {
        Self(id as u32)
    }

    fn bit(self) -> u64 {
        1 << (self.0 % 64)
    }
}

/// Something that relies on a part of an object.
#[derive(Clone, Copy, Collect)]
#[collect(no_drop)]
enum Reader<'gc> {
    Results(Gc<'gc, Results<'gc>>),

    /// What's known about an element of a list.
    Row(Gc<'gc, Row<'gc>>),

    /// Only the receiver owns these results. An object it read from can outlive the whole scene.
    OwnResults(GcWeak<'gc, OwnResults<'gc>>),
}

impl Reader<'_> {
    /// Whether it still matters if something changes that this relies on.
    fn is_needed(&self) -> bool {
        match self {
            Self::Results(results) => results.is_needed(),
            Self::Row(row) => row.is_needed(),
            Self::OwnResults(results) => !results.is_dropped(),
        }
    }
}

#[derive(Collect)]
#[collect(no_drop)]
struct Entry<'gc> {
    part: Part,

    /// The columns of the row that rely on the part, or which of an object's results.
    columns: Columns,

    reader: Reader<'gc>,
}

/// The results that rely on what's in an object.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Readers<'gc> {
    list: RefLock<Vec<Entry<'gc>>>,

    /// Has a bit set for each of the parts in the list, which can be the same one for several.
    parts: Cell<u64>,

    /// Whether this just marks the objects that were created during a certain watch.
    is_marker: bool,

    /// What small methods return for the object itself.
    own_results: Lock<Option<Gc<'gc, OwnResults<'gc>>>>,
}

/// The most readers of an object. There are so many of them only if it's shared by many others, and
/// then it takes too long to find out who knows about it already.
const MAX_READERS: usize = 2048;

impl<'gc> Readers<'gc> {
    fn new() -> Self {
        Self {
            list: RefLock::new(Vec::new()),
            parts: Cell::new(0),
            is_marker: false,
            own_results: Lock::new(None),
        }
    }

    pub fn marker() -> Self {
        Self {
            is_marker: true,
            ..Self::new()
        }
    }

    pub fn is_marker(&self) -> bool {
        self.is_marker
    }

    /// Has an object drop some results as soon as the given part of it changes.
    pub fn let_know(
        object: Object<'gc>,
        part: Part,
        results: Gc<'gc, Results<'gc>>,
        mc: &Mutation<'gc>,
    ) {
        let readers = Self::of(object, mc);
        let is_known = |entry: &Entry<'gc>| match entry.reader {
            Reader::Results(r) => entry.part == part && Gc::ptr_eq(r, results),
            _ => false,
        };
        if !results.is_valid() || readers.list.borrow().iter().any(is_known) {
            return;
        }
        if !Self::add(readers, part, 0, Reader::Results(results), mc) {
            // Without this dependency neither a watched method nor a search index is safe to use.
            Results::invalidate(results, mc);
        }
    }

    /// Has objects make some columns of a row be forgotten each time that the given parts of them
    /// change. Returns whether that was possible.
    pub fn let_row_know(
        parts: &[(Object<'gc>, Part)],
        row: Gc<'gc, Row<'gc>>,
        columns: Columns,
        mc: &Mutation<'gc>,
    ) -> bool {
        Self::let_reader_know(parts, Reader::Row(row), columns, mc)
    }

    /// The same for some of the results of an object.
    pub fn let_results_know(
        parts: &[(Object<'gc>, Part)],
        results: Gc<'gc, OwnResults<'gc>>,
        which: Columns,
        mc: &Mutation<'gc>,
    ) -> bool {
        Self::let_reader_know(parts, Reader::OwnResults(Gc::downgrade(results)), which, mc)
    }

    fn let_reader_know(
        parts: &[(Object<'gc>, Part)],
        reader: Reader<'gc>,
        columns: Columns,
        mc: &Mutation<'gc>,
    ) -> bool {
        let mut added = smallvec::SmallVec::<[_; 8]>::new();
        for &(object, part) in parts {
            let readers = Self::of(object, mc);
            let is_known = |entry: &Entry<'gc>| {
                entry.part == part
                    && entry.columns & columns == columns
                    && match (entry.reader, reader) {
                        (Reader::Row(a), Reader::Row(b)) => Gc::ptr_eq(a, b),
                        (Reader::OwnResults(a), Reader::OwnResults(b)) => GcWeak::ptr_eq(a, b),
                        _ => false,
                    }
            };
            if readers.parts.get() & part.bit() != 0 && readers.list.borrow().iter().any(is_known) {
                continue;
            }
            if !Self::add(readers, part, columns, reader, mc) {
                // A result is only kept if every dependency fits. Undo just the new entries.
                for earlier in added.into_iter().rev() {
                    unlock!(Gc::write(mc, earlier), Readers, list)
                        .borrow_mut()
                        .pop();
                }
                return false;
            }
            added.push(readers);
        }
        true
    }

    #[inline(always)]
    pub fn own_results(&self) -> Option<Gc<'gc, OwnResults<'gc>>> {
        self.own_results.get()
    }

    pub fn own_results_or_new(object: Object<'gc>, mc: &Mutation<'gc>) -> Gc<'gc, OwnResults<'gc>> {
        let readers = Self::of(object, mc);
        readers.own_results().unwrap_or_else(|| {
            let results = Gc::new(mc, OwnResults::new());
            unlock!(Gc::write(mc, readers), Readers, own_results).set(Some(results));
            results
        })
    }

    fn of(object: Object<'gc>, mc: &Mutation<'gc>) -> Gc<'gc, Self> {
        let object = object.base();
        match object.readers() {
            Some(readers) if !readers.is_marker() => readers,
            _ => {
                let readers = Gc::new(mc, Self::new());
                object.set_readers(readers, mc);
                readers
            }
        }
    }

    fn add(
        this: Gc<'gc, Self>,
        part: Part,
        columns: Columns,
        reader: Reader<'gc>,
        mc: &Mutation<'gc>,
    ) -> bool {
        let mut list = unlock!(Gc::write(mc, this), Readers, list).borrow_mut();
        if list.len() == list.capacity() || list.len() >= MAX_READERS {
            list.retain(|entry| entry.reader.is_needed());
            if list.len() >= MAX_READERS {
                return false;
            }
        }
        list.push(Entry {
            part,
            columns,
            reader,
        });
        this.parts.set(this.parts.get() | part.bit());
        true
    }

    /// Drops everything that relies on the given part of the object.
    #[inline]
    pub fn note_change(this: Gc<'gc, Self>, part: Part, mc: &Mutation<'gc>) {
        if this.parts.get() & part.bit() != 0 {
            Self::note_probable_change(this, part, mc);
        }
    }

    fn note_probable_change(this: Gc<'gc, Self>, part: Part, mc: &Mutation<'gc>) {
        let mut needs_cleanup = false;
        for entry in this.list.borrow().iter().filter(|e| e.part == part) {
            match entry.reader {
                Reader::Results(_) => needs_cleanup = true,
                Reader::Row(row) => row.forget(entry.columns),
                Reader::OwnResults(results) => match results.upgrade(mc) {
                    Some(results) => OwnResults::forget(results, entry.columns, mc),
                    None => needs_cleanup = true,
                },
            }
        }
        if !needs_cleanup {
            return;
        }

        let mut list = unlock!(Gc::write(mc, this), Readers, list).borrow_mut();
        list.retain(|entry| match entry.reader {
            Reader::Results(results) if entry.part == part => {
                Results::invalidate(results, mc);
                false
            }
            reader => reader.is_needed(),
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// The results are right.
    Valid,

    /// The results are gone, but others might still have been worked out with their help.
    Dropped,

    /// Something that the results relied on has changed.
    Invalid,
}

/// What a method came to for a certain receiver, by its arguments.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Results<'gc> {
    #[collect(require_static)]
    state: Cell<State>,

    list: RefLock<HashTable<KeptResult<'gc>>>,

    /// The results that were worked out with the help of these.
    users: RefLock<Vec<Gc<'gc, Results<'gc>>>>,
}

#[derive(Collect)]
#[collect(no_drop)]
struct KeptResult<'gc> {
    arguments: Box<[Value<'gc>]>,
    value: Value<'gc>,

    /// How much work it was to get this result.
    work: u64,

    /// The last period in which it was of use.
    last_use: Cell<u32>,
}

impl<'gc> Results<'gc> {
    fn new() -> Self {
        Self {
            state: Cell::new(State::Valid),
            list: Default::default(),
            users: RefLock::new(Vec::new()),
        }
    }

    /// For a watch that doesn't need to know what the method relies on.
    pub fn for_nothing(mc: &Mutation<'gc>) -> Gc<'gc, Self> {
        let results = Self::new();
        results.state.set(State::Invalid);
        Gc::new(mc, results)
    }

    /// For something else than results that relies on what's in some objects.
    pub fn for_index(mc: &Mutation<'gc>) -> Gc<'gc, Self> {
        Gc::new(mc, Self::new())
    }

    pub fn is_valid(&self) -> bool {
        self.state.get() == State::Valid
    }

    /// Whether it still matters if something changes that these results rely on.
    fn is_needed(&self) -> bool {
        match self.state.get() {
            State::Valid => true,
            State::Dropped => self.users.borrow().iter().any(|user| user.is_needed()),
            State::Invalid => false,
        }
    }

    /// Returns the result for the given arguments, along with how much work it was.
    pub fn find(&self, arguments: &[Cell<Value<'gc>>], period: u32) -> Option<(Value<'gc>, u64)> {
        let hash = hash_values(arguments.iter().map(Cell::get));
        self.list
            .borrow()
            .find(hash, |kept| {
                kept.arguments
                    .iter()
                    .zip(arguments)
                    .all(|(a, b)| is_same(*a, b.get()))
            })
            .map(|kept| {
                kept.last_use.set(period);
                (kept.value, kept.work)
            })
    }

    pub fn keep(
        this: Gc<'gc, Self>,
        arguments: Box<[Value<'gc>]>,
        value: Value<'gc>,
        work: u64,
        period: u32,
        mc: &Mutation<'gc>,
    ) {
        let hash_kept = |kept: &KeptResult<'gc>| hash_values(kept.arguments.iter().copied());
        let kept = KeptResult {
            arguments,
            value,
            work,
            last_use: Cell::new(period),
        };

        let mut list = unlock!(Gc::write(mc, this), Results, list).borrow_mut();
        if list.len() >= MAX_RESULTS {
            list.clear();
        }
        list.insert_unique(hash_kept(&kept), kept, hash_kept);
    }

    /// Has the given results be dropped as well when these are.
    pub fn add_user(this: Gc<'gc, Self>, user: Gc<'gc, Results<'gc>>, mc: &Mutation<'gc>) {
        if Gc::ptr_eq(this, user) || this.users.borrow().iter().any(|u| Gc::ptr_eq(*u, user)) {
            return;
        }

        let mut users = unlock!(Gc::write(mc, this), Results, users).borrow_mut();
        users.retain(|user| user.is_needed());
        users.push(user);
    }

    pub fn invalidate(this: Gc<'gc, Self>, mc: &Mutation<'gc>) {
        if this.state.replace(State::Invalid) == State::Invalid {
            return;
        }

        let write = Gc::write(mc, this);
        *unlock!(write, Results, list).borrow_mut() = HashTable::new();
        let users = std::mem::take(&mut *unlock!(write, Results, users).borrow_mut());
        for user in users {
            Self::invalidate(user, mc);
        }
    }

    /// Drops the results that haven't been used since the given period. Returns whether any are left.
    fn drop_unused(this: Gc<'gc, Self>, since: u32, mc: &Mutation<'gc>) -> bool {
        let is_used = |kept: &KeptResult<'gc>| kept.last_use.get() >= since;
        if !this.list.borrow().iter().all(is_used) {
            let mut list = unlock!(Gc::write(mc, this), Results, list).borrow_mut();
            list.retain(|kept| is_used(kept));
        }
        this.is_valid() && !this.list.borrow().is_empty()
    }

    fn drop_all(this: Gc<'gc, Self>, mc: &Mutation<'gc>) {
        if this.is_valid() {
            this.state.set(State::Dropped);
            let write = Gc::write(mc, this);
            *unlock!(write, Results, list).borrow_mut() = HashTable::new();
        }
    }
}

/// The results of a method.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Memo<'gc> {
    receivers: RefLock<FnvHashMap<ValueKey<'gc>, Gc<'gc, Results<'gc>>>>,

    /// How often a result has been used.
    uses: Cell<u32>,

    /// How much work that has saved during this period.
    saved: Cell<u64>,

    /// How much work it has taken to get the results during this period.
    spent: Cell<u64>,

    /// How often the method has done the same thing in spite of different random numbers.
    rehearsals: Cell<u32>,
}

impl<'gc> Memo<'gc> {
    pub fn new() -> Self {
        Self {
            receivers: Default::default(),
            uses: Cell::new(0),
            saved: Cell::new(0),
            spent: Cell::new(0),
            rehearsals: Cell::new(0),
        }
    }

    /// The results for the given receiver, if there are any that can be used.
    pub fn results(&self, receiver: Value<'gc>) -> Option<Gc<'gc, Results<'gc>>> {
        self.receivers
            .borrow()
            .get(&ValueKey(receiver))
            .copied()
            .filter(|results| results.is_valid())
    }

    pub fn results_or_new(
        this: Gc<'gc, Self>,
        receiver: Value<'gc>,
        mc: &Mutation<'gc>,
    ) -> Gc<'gc, Results<'gc>> {
        this.results(receiver).unwrap_or_else(|| {
            let results = Gc::new(mc, Results::new());
            let mut receivers = unlock!(Gc::write(mc, this), Memo, receivers).borrow_mut();
            if receivers.len() >= MAX_RECEIVERS {
                for (_, results) in receivers.drain() {
                    Results::drop_all(results, mc);
                }
            }
            receivers.insert(ValueKey(receiver), results);
            results
        })
    }

    /// Takes note of a result having been used. Returns how often that has happened so far.
    pub fn note_use(&self, work: u64) -> u32 {
        let uses = self.uses.get().wrapping_add(1);
        self.uses.set(uses);
        self.saved.set(self.saved.get() + work);
        uses
    }

    /// Takes note of the method having been watched. Returns whether that's still worth it.
    pub fn note_watch(&self, work: u64, times: u64) -> bool {
        let cost = work * COST_OF_WATCHING;
        self.spent.set(self.spent.get() + cost * times);
        self.spent.get() <= self.saved.get() + cost * MAX_FRUITLESS_WATCHES
    }

    pub fn rehearsals(&self) -> u32 {
        self.rehearsals.get()
    }

    pub fn note_rehearsals(&self, count: u32) {
        self.rehearsals.set(self.rehearsals.get() + count);
    }

    fn drop_unused(this: Gc<'gc, Self>, since: u32, mc: &Mutation<'gc>) {
        let mut receivers = unlock!(Gc::write(mc, this), Memo, receivers).borrow_mut();
        receivers.retain(|_, results| {
            let has_results = Results::drop_unused(*results, since, mc);
            if !has_results {
                Results::drop_all(*results, mc);
            }
            has_results
        });
    }

    pub fn drop_all(this: Gc<'gc, Self>, mc: &Mutation<'gc>) {
        let mut receivers = unlock!(Gc::write(mc, this), Memo, receivers).borrow_mut();
        for (_, results) in receivers.drain() {
            Results::drop_all(results, mc);
        }
    }
}

/// Something that methods do in many movies, and that's a lot faster without them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    None,

    /// It looks like all that the method does is to decompress data, but that hasn't been tested yet.
    MaybeDecompressor,

    /// See `activation::decompressor`.
    Decompressor {
        /// Where its object has the data.
        slot: usize,

        /// What it returns once it's done.
        result: i32,
    },

    /// It looks like this is all that the method does, but that hasn't been tested yet.
    MaybeDecoder(Decoder),

    /// See `activation::decoder`.
    Decoder(Decoder),
}

/// A way to turn data into something else.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Decoder {
    /// Takes a string, and returns a `ByteArray`.
    Base64,

    /// Takes a `ByteArray` along with another one as the key, and returns a third one.
    Xxtea,
}

/// Finds out whether it's worth it to keep the results of a method.
#[derive(Collect)]
#[collect(require_static)]
pub struct Trial {
    shortcut: Cell<Shortcut>,

    /// The period until which the method just gets run.
    not_before: Cell<u32>,

    calls: Cell<u32>,
    work: Cell<u64>,

    /// How often this didn't work out.
    failures: Cell<u32>,
}

impl Trial {
    pub fn new() -> Self {
        Self {
            shortcut: Cell::new(Shortcut::None),
            // If keeping results is disabled, this is never reached
            not_before: Cell::new(1),
            calls: Cell::new(0),
            work: Cell::new(0),
            failures: Cell::new(0),
        }
    }

    #[inline]
    pub fn shortcut(&self) -> Shortcut {
        self.shortcut.get()
    }

    /// Unless this is `None`, the method always gets run with `Activation::run_memoized`.
    pub fn set_shortcut(&self, shortcut: Shortcut) {
        self.shortcut.set(shortcut);
        self.not_before.set((shortcut == Shortcut::None) as u32);
    }

    pub fn is_over(&self, settings: &MemoSettings) -> bool {
        self.calls.get() >= settings.trial_calls
    }

    /// Takes note of how much work a call was.
    pub fn note_call(&self, work: u64, memos: &Memos<'_>) {
        self.calls.set(self.calls.get() + 1);
        self.work.set(self.work.get() + work);

        let settings = &memos.settings;
        if self.is_over(settings) && self.work.get() < settings.min_work * self.calls.get() as u64 {
            self.put_off(memos);
        }
    }

    /// Leaves the method alone for some time, which gets longer each time that this happens.
    pub fn put_off(&self, memos: &Memos<'_>) {
        let failures = self.failures.get() + 1;
        self.failures.set(failures);
        self.not_before
            .set(memos.period + (memos.settings.pause << failures.min(12)));
        self.restart();
    }

    pub fn give_up(&self) {
        self.not_before.set(u32::MAX);
    }

    fn restart(&self) {
        self.calls.set(0);
        self.work.set(0);
    }
}

/// How a method is being watched.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Watcher<'gc> {
    /// The results that rely on what the method reads.
    pub results: Gc<'gc, Results<'gc>>,

    /// Marks the objects that have been created since the watch began.
    pub created: Gc<'gc, Readers<'gc>>,

    /// Set if the method is run once more, only to see whether it does the same again.
    #[collect(require_static)]
    pub rehearsal: Option<Rehearsal>,

    pub has_asked_for_random_numbers: bool,

    /// Stands for the way that the method has taken through its instructions.
    pub path: u64,

    /// The number of instructions so far.
    pub steps: u32,
}

#[derive(Clone, Copy)]
pub enum Rehearsal {
    /// With any random numbers.
    Random,

    /// With this number whenever a random one is asked for.
    Fixed(f64),
}

impl Watcher<'_> {
    pub fn note_step(&mut self, step: usize) {
        self.path = (self.path.rotate_left(5) ^ step as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.steps += 1;
    }
}

/// What has come out of keeping results so far.
#[derive(Clone, Copy, Default, Debug)]
pub struct MemoStatistics {
    /// How often a result has been used.
    pub uses: u64,

    /// How much work that has saved, see `Activation::work_done`.
    pub saved_work: u64,

    /// How often methods have been watched.
    pub watches: u64,

    /// How often results have been checked, and how many of them were wrong.
    pub checks: u64,
    pub mistakes: u64,

    /// How often data was decompressed or decoded instead of running a method that would have done so.
    pub decompressions: u64,
}

/// Everything to do with keeping results that isn't stored with the methods or objects.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Memos<'gc> {
    #[collect(require_static)]
    pub settings: MemoSettings,

    #[collect(require_static)]
    pub statistics: MemoStatistics,

    pub watcher: Option<Watcher<'gc>>,

    /// Set while a method is being run to check its result.
    pub is_checking: bool,

    /// How many formulas and lists there have been since the last check of one.
    pub unchecked_formulas: u32,
    pub unchecked_lists: u32,

    /// The current period. 0 means that no results are kept at all.
    period: u32,
    frames: u32,

    /// The methods that there are results for.
    methods: Vec<Method<'gc>>,

    /// What's known about the elements of lists.
    tables: Vec<Gc<'gc, Table<'gc>>>,

    /// The small methods that could be worth it to keep results of.
    pub candidates: Candidates,

    /// What native functions do, by their addresses.
    #[collect(require_static)]
    pub effects: FnvHashMap<usize, Effect>,
}

impl<'gc> Memos<'gc> {
    pub fn new() -> Self {
        Self {
            settings: Default::default(),
            statistics: Default::default(),
            watcher: None,
            is_checking: false,
            unchecked_formulas: 0,
            unchecked_lists: 0,
            period: 1,
            frames: 0,
            methods: Vec::new(),
            tables: Vec::new(),
            candidates: Candidates::new(),
            effects: Default::default(),
        }
    }

    pub fn set_settings(&mut self, settings: MemoSettings) {
        self.settings = settings;
        self.period = settings.is_enabled as u32;
    }

    pub fn period(&self) -> u32 {
        self.period
    }

    #[inline(always)]
    pub fn is_watching(&self) -> bool {
        self.watcher.is_some()
    }

    /// Whether the given method gets run with `Activation::run_memoized`.
    #[inline(always)]
    pub fn concern(&self, method: Method<'gc>) -> bool {
        self.is_watching() || self.is_due(method)
    }

    #[inline(always)]
    pub fn is_due(&self, method: Method<'gc>) -> bool {
        method.trial().not_before.get() <= self.period
    }

    /// What the given native function does besides returning a value, if that's known.
    pub fn effect_of(&self, native_method: NativeMethodImpl) -> Option<Effect> {
        self.effects.get(&(native_method as usize)).copied()
    }

    /// The random number to use, if it isn't up to chance.
    pub fn random_number(&mut self) -> Option<f64> {
        let watcher = self.watcher.as_mut()?;
        watcher.has_asked_for_random_numbers = true;
        match watcher.rehearsal {
            Some(Rehearsal::Fixed(number)) => Some(number),
            _ => None,
        }
    }

    pub fn memo_of(&mut self, method: Method<'gc>, mc: &Mutation<'gc>) -> Gc<'gc, Memo<'gc>> {
        if !self.methods.contains(&method) {
            self.methods.push(method);
        }
        method.memo_or_init(mc)
    }

    pub fn note_table_use(&mut self, table: Gc<'gc, Table<'gc>>) {
        if table.note_use(self.period) {
            self.tables.push(table);
        }
    }

    /// Drops the results that haven't been of much use lately.
    pub fn end_frame(&mut self, mc: &Mutation<'gc>) {
        self.frames += 1;
        if self.frames < FRAMES_PER_PERIOD || self.period == 0 {
            return;
        }
        self.frames = 0;
        self.period += 1;

        let mut methods = std::mem::take(&mut self.methods);
        methods.retain(|method| {
            let memo = method.memo_or_init(mc);
            let is_useful = memo.saved.take() > memo.spent.take();
            let is_kept = is_useful && self.is_due(*method);
            if is_kept {
                Memo::drop_unused(memo, self.period - 1, mc);
            } else {
                Memo::drop_all(memo, mc);
                method.trial().restart();
            }
            is_kept
        });
        self.methods = methods;

        let since = self.period - 1;
        self.tables
            .retain(|table| Table::drop_unused(*table, since, mc));
    }
}

/// Whether two values can't be told apart.
pub fn is_same<'gc>(a: Value<'gc>, b: Value<'gc>) -> bool {
    match (a, b) {
        (Value::String(a), Value::String(b)) => a == b,
        (a, b) => ValueKey(a) == ValueKey(b),
    }
}

fn hash_values<'gc>(values: impl Iterator<Item = Value<'gc>>) -> u64 {
    let mut hasher = FnvHasher::default();
    for value in values {
        match value {
            Value::String(string) => string.hash(&mut hasher),
            value => ValueKey(value).hash(&mut hasher),
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_object_has_a_bounded_number_of_readers() {
        gc_arena::arena::rootless_mutate(|mc| {
            let shared = Gc::new(mc, Readers::new());
            let add = |result| Readers::add(shared, Part::CONTENTS, 0, Reader::Results(result), mc);
            let first = Results::for_index(mc);
            assert!(add(first));
            for _ in 1..MAX_READERS {
                assert!(add(Results::for_index(mc)));
            }
            assert!(!add(Results::for_index(mc)));
            assert_eq!(shared.list.borrow().len(), MAX_READERS);
            Results::invalidate(first, mc);
            let next = Results::for_index(mc);
            assert!(add(next));
            Readers::note_change(shared, Part::CONTENTS, mc);
            assert!(!next.is_valid());
            assert!(shared.list.borrow().is_empty());
        });
    }
}
