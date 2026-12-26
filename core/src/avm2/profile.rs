//! Finds out what takes the time in a movie, for as long as someone wants to know.
//!
//! Another thread only adds up how much time passes. Whenever the movie calls a function or returns
//! from one, that time belongs to the function that has run until then. The player also tells what else
//! it does, with [`enter`]. As long as nobody wants to know, no time ever passes for this, and that's all
//! that has to be looked at.

use crate::avm2::function::display_function;
use crate::avm2::method::Method;
use crate::string::WString;
use fnv::FnvHashMap;
use std::cell::RefCell;
use std::fmt::Write;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::Duration;
use web_time::Instant;

const INTERVAL: Duration = Duration::from_millis(1);

/// How many functions a report lists, and how many lines it has for how they call each other.
const MAX_FUNCTIONS: usize = 30;
const MAX_LINES: usize = 90;

/// Parts of the time that are smaller than this aren't worth a line.
const MIN_PART: f64 = 0.01;

/// The time that doesn't belong to anything yet, in microseconds.
static PASSED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static PROFILE: RefCell<Option<Profile>> = const { RefCell::new(None) };
}

/// A function that was called by its parent, or something that the player does.
struct Call {
    function: usize,
    children: Vec<usize>,

    /// How long it has run, without what it has called.
    time: u64,
}

struct Profile {
    is_running: Arc<AtomicBool>,

    /// What the player does, other than functions of the movie.
    section: &'static str,

    /// By their addresses, along with those of the sections.
    names: FnvHashMap<usize, Rc<str>>,

    /// The first one stands for everything together. All others come after their parents.
    calls: Vec<Call>,
}

impl Profile {
    fn new(is_running: Arc<AtomicBool>) -> Self {
        Self {
            is_running,
            section: "",
            names: FnvHashMap::default(),
            calls: vec![Call::new(0)],
        }
    }

    fn child(&mut self, parent: usize, function: usize) -> usize {
        let mut children = self.calls[parent].children.iter().copied();
        if let Some(known) = children.find(|child| self.calls[*child].function == function) {
            return known;
        }
        let new = self.calls.len();
        self.calls.push(Call::new(function));
        self.calls[parent].children.push(new);
        new
    }

    fn add(&mut self, stack: &[Method<'_>], time: u64) {
        let section = self.section.as_ptr() as usize;
        self.names
            .entry(section)
            .or_insert_with(|| self.section.into());
        let mut call = self.child(0, section);
        for method in stack {
            let function = method.as_ptr() as usize;
            self.names
                .entry(function)
                .or_insert_with(|| name_of(*method));
            call = self.child(call, function);
        }
        self.calls[call].time += time;
    }

    /// Describes where the time went since the last time, in milliseconds.
    fn report(&mut self) -> String {
        let calls = std::mem::replace(&mut self.calls, vec![Call::new(0)]);
        let mut totals: Vec<u64> = calls.iter().map(|call| call.time).collect();
        for (i, call) in calls.iter().enumerate().rev() {
            totals[i] += call
                .children
                .iter()
                .map(|child| totals[*child])
                .sum::<u64>();
        }

        let mut own = FnvHashMap::<usize, u64>::default();
        for call in &calls {
            *own.entry(call.function).or_default() += call.time;
        }
        let mut whole = FnvHashMap::default();
        add_whole_times(&calls, &totals, 0, &mut Vec::new(), &mut whole);
        whole.remove(&0);

        let mut report = Report {
            names: &self.names,
            calls: &calls,
            totals: &totals,
            text: String::new(),
            lines: 0,
        };
        report.list("functions by their own time", own);
        report.list("functions with what they call", whole);
        report.text += "how they call each other:\n";
        report.tree(0, 0);
        report.text
    }
}

impl Call {
    fn new(function: usize) -> Self {
        Self {
            function,
            children: Vec::new(),
            time: 0,
        }
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        self.is_running.store(false, Ordering::Relaxed);
    }
}

/// Adds up how long each function has run along with everything that it has called. A function that calls
/// itself only counts once.
fn add_whole_times(
    calls: &[Call],
    totals: &[u64],
    call: usize,
    path: &mut Vec<usize>,
    times: &mut FnvHashMap<usize, u64>,
) {
    let function = calls[call].function;
    if !path.contains(&function) {
        *times.entry(function).or_default() += totals[call];
    }
    path.push(function);
    for child in &calls[call].children {
        add_whole_times(calls, totals, *child, path, times);
    }
    path.pop();
}

struct Report<'a> {
    names: &'a FnvHashMap<usize, Rc<str>>,
    calls: &'a [Call],
    totals: &'a [u64],
    text: String,
    lines: usize,
}

impl Report<'_> {
    fn name(&self, function: usize) -> &str {
        self.names.get(&function).map_or("everything", |name| name)
    }

    fn part(&self, time: u64) -> f64 {
        time as f64 / self.totals[0].max(1) as f64
    }

    fn list(&mut self, title: &str, times: FnvHashMap<usize, u64>) {
        let mut times: Vec<_> = times.into_iter().collect();
        times.sort_unstable_by_key(|(_, time)| std::cmp::Reverse(*time));
        self.text += title;
        self.text += ":\n";
        for (function, time) in times.into_iter().take(MAX_FUNCTIONS) {
            if self.part(time) < MIN_PART / 4.0 {
                break;
            }
            self.line(time, 0, function);
            self.text.push('\n');
        }
    }

    fn line(&mut self, time: u64, level: usize, function: usize) {
        let (part, time) = (self.part(time) * 100.0, time as f64 / 1_000.0);
        let name = self.name(function).to_string();
        let _ = write!(
            self.text,
            "{part:6.1}% {time:8.1} {:1$}{name}",
            "",
            level * 2
        );
    }

    fn tree(&mut self, call: usize, level: usize) {
        if self.lines >= MAX_LINES {
            return;
        }
        self.lines += 1;
        self.line(self.totals[call], level, self.calls[call].function);

        // A function that hardly does anything but call another one doesn't need a line of its own
        let mut call = call;
        while let [child] = self.calls[call].children[..]
            && self.part(self.totals[call] - self.totals[child]) < MIN_PART / 2.0
        {
            call = child;
            self.text += " > ";
            self.text += &self.name(self.calls[call].function).to_string();
        }
        if self.part(self.calls[call].time) >= MIN_PART && !self.calls[call].children.is_empty() {
            let own_time = self.calls[call].time as f64 / 1_000.0;
            let _ = write!(self.text, "   ({own_time:.1} on its own)");
        }
        self.text.push('\n');

        let mut children = self.calls[call].children.clone();
        children.retain(|child| self.part(self.totals[*child]) >= MIN_PART);
        children.sort_unstable_by_key(|child| std::cmp::Reverse(self.totals[*child]));
        for child in children {
            self.tree(child, level + 1);
        }
    }
}

/// Movies can have names that would make a mess of the report.
fn name_of(method: Method<'_>) -> Rc<str> {
    let mut name = WString::new();
    display_function(&mut name, method);
    let mut clean = String::new();
    for c in name.to_utf8_lossy().chars() {
        if c.is_control() {
            clean.extend(c.escape_default());
        } else {
            clean.push(c);
        }
    }
    clean.into()
}

/// Begins to find that out for the movie that runs on this thread.
pub fn start() {
    let is_running = Arc::new(AtomicBool::new(true));
    let is_wanted = is_running.clone();
    let run = move || {
        let mut last = Instant::now();
        while is_wanted.load(Ordering::Relaxed) {
            thread::sleep(INTERVAL);
            let now = Instant::now();
            let passed = now.duration_since(last).as_micros() as u32;
            PASSED.fetch_add(passed, Ordering::Relaxed);
            last = now;
        }
        PASSED.store(0, Ordering::Relaxed);
    };
    if let Err(e) = thread::Builder::new().name("profile".into()).spawn(run) {
        return tracing::error!("Can't measure anything: {e}");
    }
    PROFILE.set(Some(Profile::new(is_running)));
}

pub fn stop() {
    PROFILE.set(None);
}

/// Describes what has taken the time since the last report, or since the start.
pub fn report() -> String {
    note(&[]);
    PROFILE.with_borrow_mut(|profile| profile.as_mut().map(Profile::report).unwrap_or_default())
}

/// Tells that the player does something else from now on, until the next time that this is called.
pub fn enter(section: &'static str) {
    if is_due() {
        note(&[]);
    }
    PROFILE.with_borrow_mut(|profile| {
        if let Some(profile) = profile {
            profile.section = section;
        }
    });
}

/// Whether any time has passed that doesn't belong to anything yet.
#[inline(always)]
pub(super) fn is_due() -> bool {
    PASSED.load(Ordering::Relaxed) != 0
}

/// Notes that these functions have run until now, with the innermost one at the end.
#[cold]
pub(super) fn note(stack: &[Method<'_>]) {
    let time = PASSED.swap(0, Ordering::Relaxed);
    PROFILE.with_borrow_mut(|profile| {
        if let Some(profile) = profile {
            profile.add(stack, time.into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes one from the names of what was called and how long that took.
    fn profile(paths: &[(&[&'static str], u64)]) -> Profile {
        let mut profile = Profile::new(Arc::default());
        for (path, time) in paths {
            let mut call = 0;
            for name in *path {
                let function = name.as_ptr() as usize;
                profile.names.insert(function, (*name).into());
                call = profile.child(call, function);
            }
            profile.calls[call].time += time;
        }
        profile
    }

    #[test]
    fn times_belong_to_functions_and_their_callers() {
        let (frame, update, sort) = ("frame", "Unit/update", "Array/sort");
        let mut profile = profile(&[
            (&[frame, update], 60_000),
            (&[frame, update, update, sort], 30_000),
            (&[frame, sort], 9_000),
            (&["idle"], 1_000),
        ]);
        let report = profile.report();
        let lines: Vec<_> = report.lines().map(str::trim).collect();
        let has = |line: &str| assert!(lines.contains(&line), "{line:?} isn't in\n{report}");
        has("60.0%     60.0 Unit/update");
        has("39.0%     39.0 Array/sort");
        // It has called itself, which doesn't make it take any longer
        has("90.0%     90.0 Unit/update");
        has("99.0%     99.0   frame");
        has("90.0%     90.0     Unit/update   (60.0 on its own)");
        has("30.0%     30.0       Unit/update > Array/sort");
        assert!(!profile.report().contains("Unit"), "It begins again");
    }
}
