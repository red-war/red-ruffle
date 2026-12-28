//! Finds out what takes the time in a movie, for as long as someone wants to know.
//!
//! A timer asks for a sample. At the next call or return, time since the last sample belongs to
//! the function that has run until then. Section and span boundaries use the player's clock directly,
//! so a delay in the timer never charges the next frame for the one before it.

use crate::avm2::function::display_function;
use crate::avm2::method::Method;
use crate::string::WString;
use fnv::FnvHashMap;
use std::cell::RefCell;
use std::fmt::Write;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;
use web_time::Instant;

const INTERVAL: Duration = Duration::from_millis(1);

/// How many functions a report lists, and how many lines it has for how they call each other.
const MAX_FUNCTIONS: usize = 30;
const MAX_LINES: usize = 90;

/// Parts of the time that are smaller than this aren't worth a line.
const MIN_PART: f64 = 0.01;

/// The only check in the interpreter when profiling is off.
static DUE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static PROFILE: RefCell<Option<Profile>> = const { RefCell::new(None) };
}

/// A function that was called by its parent, or something that the player does.
struct Call {
    function: usize,
    parent: usize,
    children: Vec<usize>,

    /// How long it has run, without what it has called.
    time: u64,
}

struct Profile {
    is_running: Arc<AtomicBool>,
    last: Instant,

    /// Indices into the same call tree, not another walk of the stack for each sample.
    in_span: bool,
    samples: Vec<(usize, u64)>,
    xml: XmlWork,

    /// What the player does, other than functions of the movie.
    section: &'static str,

    /// By their addresses, along with those of the sections.
    names: FnvHashMap<usize, Rc<str>>,

    /// The first one stands for everything together. All others come after their parents.
    calls: Vec<Call>,
}

/// Traversing a whole list in a loop condition can dwarf the cost of reading one child.
#[derive(Default)]
pub(super) struct XmlWork {
    pub constructed: u64,
    pub child: u64,
    pub children: u64,
    pub entries: u64,
}

pub(super) fn xml(count: impl FnOnce(&mut XmlWork)) {
    PROFILE.with_borrow_mut(|profile| {
        if let Some(profile) = profile
            && profile.in_span
        {
            count(&mut profile.xml);
        }
    });
}

impl Profile {
    fn new(is_running: Arc<AtomicBool>) -> Self {
        Self {
            is_running,
            last: Instant::now(),
            in_span: false,
            samples: Vec::new(),
            xml: XmlWork::default(),
            section: "starting",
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
        self.calls.push(Call {
            parent,
            ..Call::new(function)
        });
        self.calls[parent].children.push(new);
        new
    }

    fn note(&mut self, stack: &[Method<'_>]) {
        let now = Instant::now();
        let time = now.duration_since(self.last).as_micros() as u64;
        if time == 0 {
            return;
        }
        self.last = now;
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
        if self.in_span {
            self.samples.push((call, time));
        }
    }

    /// Only for a slow span. Keep the sections separate, even if the movie calls the same
    /// function from a frame listener and again on receiving a message from the server.
    fn slow_span(&self) -> String {
        fn ranked(times: FnvHashMap<usize, u64>) -> Vec<(usize, u64)> {
            let mut times: Vec<_> = times.into_iter().collect();
            times.sort_unstable_by_key(|&(id, us)| (std::cmp::Reverse(us), id));
            times
        }
        let mut own = FnvHashMap::default();
        let mut paths = FnvHashMap::default();
        let mut sections = FnvHashMap::default();
        let mut totals = FnvHashMap::<usize, u64>::default();
        for &(mut call, time) in &self.samples {
            if self.calls[call].parent != 0 {
                *own.entry(self.calls[call].function).or_default() += time;
                *paths.entry(call).or_default() += time;
            }
            while self.calls[call].parent != 0 {
                *totals.entry(call).or_default() += time;
                call = self.calls[call].parent;
            }
            *sections.entry(self.calls[call].function).or_default() += time;
        }

        let mut text = String::new();
        for (label, times, limit) in [("phases", sections, 12), ("sampled self", own, 6)] {
            if times.is_empty() {
                continue;
            }
            let _ = write!(text, "\n    {label} (ms):");
            for (id, us) in ranked(times).into_iter().take(limit) {
                if us < 50 {
                    break;
                }
                let _ = write!(text, " {:.1} {:.96};", us as f64 / 1e3, self.names[&id]);
            }
        }
        let XmlWork {
            constructed,
            child,
            children,
            entries,
        } = self.xml;
        if constructed + child + children > 0 {
            let _ = write!(
                text,
                "\n    XML: {constructed} constructors, {child} child(), {children} children() over {entries} entries"
            );
        }
        // Several leaves of a single event handler must not crowd out a second handler.
        // Prefer one hot path per entry point, then fill any spare lines with other leaves.
        let paths = ranked(paths);
        let mut entries = FnvHashMap::default();
        for &(leaf, _) in &paths {
            let mut root = leaf;
            while self.calls[self.calls[root].parent].parent != 0 {
                root = self.calls[root].parent;
            }
            entries.entry(root).or_insert(leaf);
        }
        let mut first: Vec<_> = entries.into_iter().collect();
        first.sort_unstable_by_key(|&(root, _)| (std::cmp::Reverse(totals[&root]), root));
        let mut chosen: Vec<_> = first.iter().take(3).map(|&(_, leaf)| leaf).collect();
        for (leaf, _) in paths {
            if chosen.len() == 3 {
                break;
            }
            if !chosen.contains(&leaf) {
                chosen.push(leaf);
            }
        }
        for mut call in chosen {
            let mut path = Vec::new();
            while self.calls[call].parent != 0 {
                path.push(call);
                call = self.calls[call].parent;
            }
            let _ = write!(
                text,
                "\n    sampled path (inclusive ms): {}",
                self.names[&self.calls[call].function]
            );
            for (i, &node) in path.iter().enumerate().rev() {
                if i >= 7 && i + 3 < path.len() {
                    if i + 4 == path.len() {
                        text += " > ...";
                    }
                    continue;
                }
                let name = &self.names[&self.calls[node].function];
                let _ = write!(text, " > {name:.96} {:.1}", totals[&node] as f64 / 1e3);
            }
        }
        text
    }

    /// Describes where the time went since the last time, in milliseconds.
    fn report(&mut self) -> String {
        self.samples.clear();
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
        let text = report.text;
        // A movie may have gone away and its addresses may be reused by another one.
        self.names.clear();
        text
    }
}

impl Call {
    fn new(function: usize) -> Self {
        Self {
            function,
            parent: 0,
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
        while is_wanted.load(Ordering::Relaxed) {
            thread::sleep(INTERVAL);
            DUE.store(true, Ordering::Relaxed);
        }
        DUE.store(false, Ordering::Relaxed);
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

/// Begins a frame or a message. No previous work or idle time belongs to it.
pub fn begin_span(section: &'static str) {
    enter(section);
    PROFILE.with_borrow_mut(|profile| {
        if let Some(profile) = profile {
            profile.samples.clear();
            profile.xml = XmlWork::default();
            profile.in_span = true;
        }
    });
}

/// Ends the span without disturbing the longer running report. Ordinary frames don't need
/// any sorting, symbol formatting or additional traversal of the call tree.
pub fn end_span(describe: bool) -> String {
    enter("between spans");
    PROFILE.with_borrow_mut(|profile| {
        let Some(profile) = profile else {
            return String::new();
        };
        profile.in_span = false;
        let text = if describe {
            profile.slow_span()
        } else {
            String::new()
        };
        profile.samples.clear();
        text
    })
}

/// Tells that the player does something else from now on. Returns the previous section.
pub fn enter(section: &'static str) -> &'static str {
    PROFILE.with_borrow_mut(|profile| {
        if let Some(profile) = profile {
            profile.note(&[]);
            std::mem::replace(&mut profile.section, section)
        } else {
            ""
        }
    })
}

#[inline(always)]
pub(super) fn is_due() -> bool {
    DUE.load(Ordering::Relaxed)
}

/// Notes that these functions have run until now, with the innermost one at the end.
#[cold]
pub(super) fn note(stack: &[Method<'_>]) {
    DUE.store(false, Ordering::Relaxed);
    PROFILE.with_borrow_mut(|profile| {
        if let Some(profile) = profile {
            profile.note(stack);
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
    fn slow_spans_keep_their_own_paths_and_leave_the_interval_intact() {
        let mut profile = profile(&[
            (&["waiting"], 1_000_000),
            (&["enter frame", "Panel/update", "Text/find"], 73_000),
            (&["sockets", "Reply", "Text/find"], 22_000),
            (&["update GC"], 5_000),
        ]);
        profile
            .samples
            .extend([(4, 73_000), (7, 22_000), (8, 5_000)]);
        let span = profile.slow_span();
        assert!(!span.contains("waiting"));
        assert!(span.contains("95.0 Text/find"));
        assert!(span.contains("enter frame > Panel/update 73.0 > Text/find 73.0"));
        assert!(span.contains("sockets > Reply 22.0 > Text/find 22.0"));
        assert!(span.contains("5.0 update GC"));
        profile.samples.clear();
        profile.samples.push((7, 22_000));
        assert!(!profile.slow_span().contains("Panel"));
        let report = profile.report();
        assert!(report.contains("1000.0 waiting"));
        assert!(report.contains("95.0 Text/find"));
        assert!(profile.slow_span().is_empty());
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
