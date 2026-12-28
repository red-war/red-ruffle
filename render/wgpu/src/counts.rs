//! Counts what it takes to draw, for those who want to know why that's slow. It's the same for all
//! backends within a program.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

static IS_WANTED: AtomicBool = AtomicBool::new(false);

static PASSES: AtomicU32 = AtomicU32::new(0);
static DRAWS: AtomicU32 = AtomicU32::new(0);
static INSTANCES: AtomicU32 = AtomicU32::new(0);
static FILTERS: AtomicU32 = AtomicU32::new(0);
static NEW_TEXTURES: AtomicU32 = AtomicU32::new(0);
static UPLOADS: AtomicU64 = AtomicU64::new(0);
static WAITING_TIME: AtomicU64 = AtomicU64::new(0);
static MEASURED: AtomicU32 = AtomicU32::new(0);
static GPU_TIME: AtomicU64 = AtomicU64::new(0);
static LONGEST_GPU_TIME: AtomicU64 = AtomicU64::new(0);
static CONFIGURE: AtomicU64 = AtomicU64::new(0);
static ACQUIRE: AtomicU64 = AtomicU64::new(0);
static SUBMIT: AtomicU64 = AtomicU64::new(0);
static PRESENT: AtomicU64 = AtomicU64::new(0);

/// Wall times on the calling thread. Unlike surface timings, these belong to the current tick.
#[derive(Default, Clone, Copy)]
pub struct Waits {
    pub queue: Duration,
    pub answer: Duration,
}

thread_local! {
    static WAITS: Cell<Waits> = Cell::default();
}

pub fn take_waits() -> Waits {
    WAITS.with(Cell::take)
}

pub(crate) enum Step {
    Configure,
    Submit,
    Present,
    Queue,
    Answer,
}

pub(crate) fn measure<R>(step: Step, work: impl FnOnce() -> R) -> R {
    if !are_wanted() {
        return work();
    }
    let start = Instant::now();
    let result = work();
    let time = start.elapsed();
    let longest = match step {
        Step::Configure => &CONFIGURE,
        Step::Submit => &SUBMIT,
        Step::Present => &PRESENT,
        Step::Queue | Step::Answer => {
            let mut waits = WAITS.get();
            if matches!(step, Step::Queue) {
                waits.queue += time;
            } else {
                waits.answer += time;
            }
            WAITS.set(waits);
            return result;
        }
    };
    longest.fetch_max(time.as_micros() as u64, Ordering::Relaxed);
    result
}

/// What has been done since the last time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counts {
    pub passes: u32,
    pub draws: u32,

    /// How many things were drawn by those.
    pub instances: u32,
    pub filters: u32,
    pub new_textures: u32,

    /// How many bytes of pictures have got to the graphics processor.
    pub uploads: u64,

    /// How long it took to get something to draw on.
    pub waiting_time: Duration,

    /// Longest individual surface operations in the reporting interval.
    pub configure: Duration,
    pub acquire: Duration,
    pub submit: Duration,
    pub present: Duration,

    /// How many pictures are known to be done, how long all of them took from the beginning of drawing
    /// until then, and the longest time among them.
    pub measured: u32,
    pub gpu_time: Duration,
    pub longest_gpu_time: Duration,
}

/// Has to be called before the first [`take`]. Some of this takes a bit of time itself.
pub fn set_wanted(is_wanted: bool) {
    IS_WANTED.store(is_wanted, Ordering::Relaxed);
    take();
}

pub(crate) fn are_wanted() -> bool {
    IS_WANTED.load(Ordering::Relaxed)
}

pub fn take() -> Counts {
    let time = |time: &AtomicU64| Duration::from_micros(time.swap(0, Ordering::Relaxed));
    Counts {
        passes: PASSES.swap(0, Ordering::Relaxed),
        draws: DRAWS.swap(0, Ordering::Relaxed),
        instances: INSTANCES.swap(0, Ordering::Relaxed),
        filters: FILTERS.swap(0, Ordering::Relaxed),
        new_textures: NEW_TEXTURES.swap(0, Ordering::Relaxed),
        uploads: UPLOADS.swap(0, Ordering::Relaxed),
        waiting_time: time(&WAITING_TIME),
        configure: time(&CONFIGURE),
        acquire: time(&ACQUIRE),
        submit: time(&SUBMIT),
        present: time(&PRESENT),
        measured: MEASURED.swap(0, Ordering::Relaxed),
        gpu_time: time(&GPU_TIME),
        longest_gpu_time: time(&LONGEST_GPU_TIME),
    }
}

pub(crate) fn add_pass() {
    PASSES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn add_draw(instances: u32) {
    DRAWS.fetch_add(1, Ordering::Relaxed);
    INSTANCES.fetch_add(instances, Ordering::Relaxed);
}

pub(crate) fn add_filter() {
    FILTERS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn add_texture() {
    NEW_TEXTURES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn add_upload(bytes: usize) {
    UPLOADS.fetch_add(bytes as u64, Ordering::Relaxed);
}

pub(crate) fn add_waiting_time(time: Duration) {
    let us = time.as_micros() as u64;
    WAITING_TIME.fetch_add(us, Ordering::Relaxed);
    ACQUIRE.fetch_max(us, Ordering::Relaxed);
}

pub(crate) fn add_gpu_time(time: Duration) {
    let time = time.as_micros() as u64;
    MEASURED.fetch_add(1, Ordering::Relaxed);
    GPU_TIME.fetch_add(time, Ordering::Relaxed);
    LONGEST_GPU_TIME.fetch_max(time, Ordering::Relaxed);
}
