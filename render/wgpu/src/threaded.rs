//! Draws on a thread of its own, so that the movie can go on in the meantime.
//!
//! Everything is drawn in the order in which the movie has asked for it. Shapes and bitmaps are made
//! on the thread of the movie, which only has to wait if it wants to know what the result looks like
//! or if it's too far ahead.
//!
//! The screen can show more pictures than the movie has frames. For that, someone has to tell when it
//! needs the next one, see `Refresher`. Everything that has moved is then shown on its way.

use crate::backend::WgpuRenderBackend;
use crate::counts;
use crate::mesh::Mesh;
use crate::target::{RenderTarget, SwapChainTarget, TextureTarget};
use crate::{Error, Texture};
use ruffle_render::backend::{
    BitmapCacheEntry, Context3D, Context3DProfile, PixelBenderOutput, PixelBenderTarget,
    RenderBackend, ShapeHandle, ViewportDimensions,
};
use ruffle_render::bitmap::{
    Bitmap, BitmapHandle, BitmapSource, PixelRegion, RgbaBufRead, SyncHandle,
};
use ruffle_render::commands::CommandList;
use ruffle_render::error::Error as BitmapError;
use ruffle_render::filters::{Filter, ShaderFilter, ShaderObject};
use ruffle_render::pixel_bender::{PixelBenderShader, PixelBenderShaderHandle};
use ruffle_render::pixel_bender_support::{ImageInputTexture, PixelBenderShaderArgument};
use ruffle_render::quality::StageQuality;
use ruffle_render::shape_utils::DistilledShape;
use std::any::Any;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};
use swf::Color;

/// Whether to find out how long pictures take. Android has times of its own for them, so it wouldn't be of any use there.
const KNOWS_DRAWING_TIME: bool = cfg!(not(target_os = "android"));

/// Getting something to draw on takes less than this unless all of it is in use.
const MAX_WAITING_TIME: Duration = Duration::from_millis(2);

/// How many frames the movie can be ahead of what is drawn.
const MAX_WAITING_FRAMES: usize = 1;

type Job<T> = Box<dyn FnOnce(&mut Painter<T>) + Send>;

/// How a frame relates to the one before.
#[derive(Clone, Copy, Debug)]
pub enum FrameTiming {
    /// The movie went on. Everything that has moved gets to its new place within the given time, which
    /// should be about as long as it takes until the next frame.
    Next(Duration),

    /// The same, but someone is waiting for this frame, so it isn't kept back until the movements of
    /// the one before have ended.
    Urgent(Duration),

    /// It's still the same frame of the movie, but someone has changed something in it and wants to see
    /// that as well.
    Same,
}

/// What an observer gets to know about each picture that was drawn.
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    /// The number of frames that the movie had submitted, including the one that is shown.
    pub frame: u64,
    pub drawing_time: Duration,
}

type Observer = Box<dyn FnMut(Picture) + Send>;

/// How long something usually takes that happens all the time.
///
/// This hardly changes because of single ones that take much longer, whatever the reason.
#[derive(Debug, Default)]
pub struct UsualTime(AtomicU32);

impl UsualTime {
    /// By how many microseconds this can change at once.
    const STEP: u32 = 32;

    /// Four out of five take less than what this gets to.
    pub fn add(&self, time: Duration) {
        let last = self.0.load(Ordering::Relaxed);
        let new = u32::try_from(time.as_micros()).unwrap_or(u32::MAX);
        let next = if new > last {
            new.min(last + 4 * Self::STEP)
        } else {
            new.max(last.saturating_sub(Self::STEP))
        };
        // It doesn't matter if another thread has done the same in the meantime
        self.0.store(next, Ordering::Relaxed);
    }

    pub fn get(&self) -> Duration {
        Duration::from_micros(self.0.load(Ordering::Relaxed).into())
    }
}

/// A frame of the movie.
struct Scene {
    clear: Color,
    commands: CommandList,
    cache_entries: Vec<BitmapCacheEntry>,
    has_motion: bool,
    frame: u64,

    /// Whether to show this with the next picture, even if that is for a time before the start.
    is_awaited: bool,

    /// When everything is at the places of the previous frame, and how long it takes to get to the new
    /// ones from there.
    start: Instant,
    duration: Duration,

    /// How far it was on its way when this was drawn last.
    drawn_progress: Option<f32>,
}

impl Scene {
    fn progress_at(&self, time: Instant) -> f32 {
        let passed = time.saturating_duration_since(self.start);
        if passed < self.duration {
            passed.as_secs_f32() / self.duration.as_secs_f32()
        } else {
            1.0
        }
    }
}

/// When to start with a frame that has just arrived, if the one before ends at the given time.
fn next_start(now: Instant, end: Instant) -> Instant {
    /// If the movie is ahead by this much, single frames can be late without anyone noticing.
    const RESERVE: Duration = Duration::from_millis(5);
    const MAX_AHEAD: Duration = Duration::from_millis(30);
    const STEP: Duration = Duration::from_micros(100);

    let ahead = end.saturating_duration_since(now).min(MAX_AHEAD);
    // Once a frame was late, the ones after it catch up with that, which leads to a larger reserve. It
    // goes away again bit by bit, but there's still enough of it if this happens every second.
    let excess = ahead.saturating_sub(RESERVE);
    now + ahead - excess.min(STEP)
}

/// Something that the movie has asked for.
enum Task<T: RenderTarget> {
    /// Changes a texture, or how the frames after it are drawn.
    Work(Box<dyn FnOnce(&mut WgpuRenderBackend<T>)>),
    Show(Scene),
}

/// What the drawing thread works with.
struct Painter<T: RenderTarget> {
    backend: WgpuRenderBackend<T>,

    /// Has an item for each frame that isn't drawn yet.
    waiting_frames: Receiver<()>,

    /// What isn't done yet, because the screen still shows an earlier frame.
    ///
    /// Movies take several steps to change a bitmap, and often clear it first. If this happened right
    /// away, those bitmaps would flicker whenever a picture is drawn in the meantime.
    tasks: VecDeque<Task<T>>,

    /// Whether there is a screen to show anything on, see `Refresher::stop`.
    has_screen: bool,

    /// What the screen shows.
    scene: Option<Scene>,

    /// Whether textures have changed since then, so that the scene can't be drawn again.
    is_outdated: bool,

    /// Whether the last picture could only be drawn once the screen had taken another one.
    has_waited: bool,

    /// The start and the duration of the last frame that has arrived.
    last_timing: Option<(Instant, Duration)>,
    last_refresh: Option<Instant>,
    observer: Option<Observer>,

    /// How long pictures take until the graphics processor is done with them, see `Refresher`.
    drawing_time: Arc<UsualTime>,

    /// See `start_recycling`.
    pictures: Sender<()>,
    is_done: bool,
}

impl<T: RenderTarget> Painter<T> {
    /// Does something along with the next frame.
    fn add_work(&mut self, work: impl FnOnce(&mut WgpuRenderBackend<T>) + 'static) {
        /// If the screen hasn't asked for a picture for this long, nobody is looking.
        const MAX_PAUSE: Duration = Duration::from_millis(100);

        self.tasks.push_back(Task::Work(Box::new(work)));
        let has_viewer = self
            .last_refresh
            .is_some_and(|last| last.elapsed() < MAX_PAUSE);
        if !has_viewer {
            self.catch_up();
        }
    }

    fn add_scene(&mut self, mut scene: Scene, timing: FrameTiming) {
        /// More than this don't fit into the time that the movie can be ahead.
        const MAX_SCENES: usize = 3;

        let now = Instant::now();
        scene.is_awaited = !matches!(timing, FrameTiming::Next(_));
        (scene.start, scene.duration) = match (timing, self.last_timing) {
            (FrameTiming::Next(duration), Some((start, last_duration))) => {
                (next_start(now, start + last_duration), duration)
            }
            (FrameTiming::Next(duration) | FrameTiming::Urgent(duration), _) => (now, duration),
            (FrameTiming::Same, Some(last_timing)) => last_timing,
            (FrameTiming::Same, None) => (now, Duration::ZERO),
        };
        self.last_timing = Some((scene.start, scene.duration));
        self.tasks.push_back(Task::Show(scene));

        let is_scene = |task: &&Task<T>| matches!(task, Task::Show(_));
        if self.tasks.iter().filter(is_scene).count() > MAX_SCENES {
            self.advance();
        }
    }

    fn perform(&mut self, task: Task<T>) {
        match task {
            Task::Work(work) => {
                work(&mut self.backend);
                self.is_outdated = true;
            }
            Task::Show(mut scene) => {
                self.backend
                    .draw_caches(std::mem::take(&mut scene.cache_entries));
                self.scene = Some(scene);
                self.is_outdated = false;
            }
        }
    }

    /// Goes on to the next frame.
    fn advance(&mut self) {
        while let Some(task) = self.tasks.pop_front() {
            let is_scene = matches!(task, Task::Show(_));
            self.perform(task);
            if is_scene {
                break;
            }
        }
    }

    /// Does everything that the movie has asked for so far.
    fn catch_up(&mut self) {
        while let Some(task) = self.tasks.pop_front() {
            self.perform(task);
        }
    }

    /// Draws what the screen should show at the given time, unless that's what it shows already.
    fn refresh(&mut self, time: Instant) {
        self.last_refresh = Some(Instant::now());
        let is_due = |task: &Task<T>| matches!(task, Task::Show(scene) if scene.is_awaited || scene.start <= time);
        while self.tasks.iter().any(is_due) {
            self.advance();
        }
        if !self.has_screen {
            return;
        }
        if std::mem::take(&mut self.has_waited) {
            // There's one too many on the way to the screen, and all after it would have to wait as well.
            return;
        }
        let Some(scene) = self.scene.as_mut().filter(|_| !self.is_outdated) else {
            return;
        };
        let progress = scene.progress_at(time);
        if scene
            .drawn_progress
            .is_some_and(|drawn| !scene.has_motion || drawn == progress)
        {
            return;
        }
        scene.drawn_progress = Some(progress);
        let commands = if scene.has_motion {
            scene.commands.in_between(progress)
        } else {
            std::mem::take(&mut scene.commands)
        };
        let (clear, frame) = (scene.clear, scene.frame);
        self.draw(clear, commands, vec![], frame);
        // On Android, there's more room for them, and it's normal to wait for a moment.
        self.has_waited = cfg!(not(target_os = "android"))
            && self.backend.target().waiting_time() > MAX_WAITING_TIME;
    }

    fn draw(
        &mut self,
        clear: Color,
        commands: CommandList,
        cache_entries: Vec<BitmapCacheEntry>,
        frame: u64,
    ) {
        let start = Instant::now();
        self.backend.submit_frame(clear, commands, cache_entries);
        let is_counted = counts::are_wanted();
        if is_counted {
            counts::add_waiting_time(self.backend.target().waiting_time());
        }
        if KNOWS_DRAWING_TIME || is_counted {
            let drawing_time = self.drawing_time.clone();
            let queue = &self.backend.descriptors().queue;
            queue.on_submitted_work_done(move || {
                let time = start.elapsed();
                drawing_time.add(time);
                if is_counted {
                    counts::add_gpu_time(time);
                }
            });
        }
        let _ = self.pictures.send(());
        if let Some(observer) = &mut self.observer {
            observer(Picture {
                frame,
                drawing_time: start.elapsed(),
            });
        }
    }
}

/// Asks the drawing thread for pictures.
pub struct Refresher<T: RenderTarget> {
    jobs: Sender<Job<T>>,

    /// The time that the thread has been asked for, until it gets to that.
    time: Arc<Mutex<Option<Instant>>>,
    drawing_time: Arc<UsualTime>,
}

impl<T: RenderTarget> Refresher<T> {
    /// To be called whenever the screen is ready for another picture, with the current time as the
    /// screen sees it. Returns whether there is still anything that draws.
    pub fn refresh(&self, time: Instant) -> bool {
        if self.lock_time().replace(time).is_some() {
            // The thread is still busy with an earlier picture, and leaves out those in between.
            return true;
        }
        let refresher = Self {
            jobs: self.jobs.clone(),
            time: self.time.clone(),
            drawing_time: self.drawing_time.clone(),
        };
        self.jobs
            .send(Box::new(move |painter| {
                let time = refresher.lock_time().take();
                if let Some(time) = time {
                    painter.refresh(time);
                }
            }))
            .is_ok()
    }

    /// How long it usually takes after `refresh` until the graphics processor is done. Isn't known on Android.
    pub fn drawing_time(&self) -> Duration {
        self.drawing_time.get()
    }

    /// Has nothing shown any more, until the backend gets another surface. The current one isn't in use
    /// once this returns. Other than the backend, this can be used while the movie is busy.
    pub fn stop(&self) {
        let (done, is_done) = sync_channel(1);
        let job = move |painter: &mut Painter<T>| {
            painter.has_screen = false;
            let _ = done.send(());
        };
        if self.jobs.send(Box::new(job)).is_ok() {
            // This fails if the thread has ended, so that nothing is shown either
            let _ = is_done.recv();
        }
    }

    fn lock_time(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.time.lock().expect("never locked for long")
    }
}

pub struct ThreadedRenderBackend<T: RenderTarget> {
    /// Only makes shapes, bitmaps and the like. Nothing is drawn with it.
    resources: WgpuRenderBackend<TextureTarget>,
    dimensions: ViewportDimensions,
    debug_info: String,

    /// `None` once this is about to be dropped.
    jobs: Option<Sender<Job<T>>>,
    waiting_frames: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
    drawing_time: Arc<UsualTime>,

    /// Whether someone asks for the pictures. Otherwise, each frame of the movie is shown once.
    has_refresher: bool,
    timing: FrameTiming,
    frames: u64,
}

/// Something with handles in it, on its way to the other thread.
struct Carried<T>(T);

// SAFETY: The traits of the handles don't say whether threads can share them. This module only gets
// those of this crate, though. The first two can be shared, see below. The handles of PixelBender
// shaders, and those of pixels that haven't been read yet, are only made on the thread of the movie
// or kept there, but never used other than by the drawing thread.
unsafe impl<T> Send for Carried<T> {}

const _: () = {
    const fn can_be_shared<T: Send + Sync>() {}
    can_be_shared::<Texture>();
    can_be_shared::<Mesh>();
};

impl<T> Carried<T> {
    /// Closures would only capture the field if they accessed it.
    fn unpack(self) -> T {
        self.0
    }
}

/// Pixels that the graphics processor has, or will have as soon as the drawing thread gets that far
/// and leaves the actual handle here.
#[derive(Clone, Debug, Default)]
struct PendingPixels(Arc<Mutex<Option<Box<dyn SyncHandle>>>>);

impl SyncHandle for PendingPixels {}

impl PendingPixels {
    fn set(&self, handle: Option<Box<dyn SyncHandle>>) {
        *self.0.lock().expect("never locked for long") = handle;
    }

    fn take(&self) -> Option<Box<dyn SyncHandle>> {
        self.0.lock().expect("never locked for long").take()
    }
}

/// Takes the place of the object that a filter was made from. That belongs to the movie, and nothing
/// is drawn with it.
#[derive(Clone, Debug)]
struct NoObject;

impl ShaderObject for NoObject {
    fn clone_box(&self) -> Box<dyn ShaderObject> {
        Box::new(self.clone())
    }

    fn equals(&self, _other: &dyn ShaderObject) -> bool {
        false
    }
}

fn without_object(filter: Filter) -> Filter {
    match filter {
        Filter::ShaderFilter(filter) => Filter::ShaderFilter(ShaderFilter {
            shader_object: Box::new(NoObject),
            ..filter
        }),
        filter => filter,
    }
}

fn to_owned(argument: &PixelBenderShaderArgument<'_>) -> PixelBenderShaderArgument<'static> {
    match argument.clone() {
        PixelBenderShaderArgument::ImageInput {
            index,
            channels,
            name,
            texture,
        } => PixelBenderShaderArgument::ImageInput {
            index,
            channels,
            name,
            texture: texture.map(|texture| match texture {
                ImageInputTexture::Bitmap(handle) => ImageInputTexture::Bitmap(handle),
                ImageInputTexture::Floats {
                    width,
                    height,
                    data,
                } => ImageInputTexture::Floats {
                    width,
                    height,
                    data,
                },
                ImageInputTexture::TextureRef(_) => {
                    unreachable!("textures are only borrowed within the renderer")
                }
            }),
        },
        PixelBenderShaderArgument::ValueInput { index, value } => {
            PixelBenderShaderArgument::ValueInput { index, value }
        }
    }
}

/// Starts a thread that takes back what the graphics processor doesn't need any more. This would
/// otherwise happen with the next submission, where it can take as long as drawing a whole picture.
/// It ends with the sender of what this expects, which has to get an item for each picture.
fn start_recycling(device: wgpu::Device, pictures: Receiver<()>) -> std::io::Result<()> {
    const INTERVAL: Duration = Duration::from_millis(3);

    /// The same for when it matters how long it takes to notice that a picture is done.
    const SHORT_INTERVAL: Duration = Duration::from_micros(500);

    let run = move || {
        while pictures.recv().is_ok() {
            // Waiting for the processor would keep others from working with the device.
            while let Ok(wgpu::PollStatus::Poll) = device.poll(wgpu::PollType::Poll) {
                let is_measured = KNOWS_DRAWING_TIME || counts::are_wanted();
                std::thread::sleep(if is_measured {
                    SHORT_INTERVAL
                } else {
                    INTERVAL
                });
            }
        }
    };
    Builder::new().name("recycling".into()).spawn(run)?;
    Ok(())
}

impl<T: RenderTarget> ThreadedRenderBackend<T>
where
    WgpuRenderBackend<T>: Send,
{
    pub fn new(backend: WgpuRenderBackend<T>) -> Result<Self, Error> {
        let descriptors = backend.descriptors().clone();
        let target = TextureTarget::new(&descriptors.device, (1, 1))?;
        let (pictures, received_pictures) = channel();
        start_recycling(descriptors.device.clone(), received_pictures)?;
        let resources = WgpuRenderBackend::new(descriptors, target)?;
        let dimensions = backend.viewport_dimensions();
        let debug_info = backend.debug_info().into_owned();

        let drawing_time = Arc::new(UsualTime::default());
        let painter_drawing_time = drawing_time.clone();
        let (jobs, received_jobs) = channel::<Job<T>>();
        let (waiting_frames, received_frames) = sync_channel(MAX_WAITING_FRAMES);
        let thread = Builder::new().name("drawing".into()).spawn(move || {
            // This isn't dropped if there's a panic. Some of wgpu's destructors would panic as well then,
            // which ends the whole process.
            let mut painter = ManuallyDrop::new(Painter {
                backend,
                waiting_frames: received_frames,
                tasks: VecDeque::new(),
                has_screen: true,
                scene: None,
                is_outdated: false,
                has_waited: false,
                last_timing: None,
                last_refresh: None,
                observer: None,
                drawing_time: painter_drawing_time,
                pictures,
                is_done: false,
            });
            for job in received_jobs {
                job(&mut painter);
                if painter.is_done {
                    break;
                }
            }
            drop(ManuallyDrop::into_inner(painter));
        })?;
        Ok(Self {
            resources,
            dimensions,
            debug_info,
            jobs: Some(jobs),
            waiting_frames,
            thread: Some(thread),
            drawing_time,
            has_refresher: false,
            timing: FrameTiming::Next(Duration::ZERO),
            frames: 0,
        })
    }
}

impl<T: RenderTarget> ThreadedRenderBackend<T> {
    /// Has the drawing thread do something after everything that the movie has asked for so far. This
    /// can take until the next frame.
    pub fn execute(&self, work: impl FnOnce(&mut WgpuRenderBackend<T>) + Send + 'static) {
        self.send(move |painter| painter.add_work(work));
    }

    /// From now on, frames are only shown when the result of this asks for a picture.
    pub fn make_refresher(&mut self) -> Refresher<T> {
        self.has_refresher = true;
        Refresher {
            jobs: self.jobs.clone().expect("only taken when this is dropped"),
            time: Default::default(),
            drawing_time: self.drawing_time.clone(),
        }
    }

    /// Sets the timing of the frames that are submitted after this.
    pub fn set_timing(&mut self, timing: FrameTiming) {
        self.timing = timing;
    }

    /// The number of frames that the movie has submitted so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Sets what the drawing thread calls after each picture.
    pub fn set_observer(&mut self, observer: impl FnMut(Picture) + Send + 'static) {
        self.send(move |painter| painter.observer = Some(Box::new(observer)));
    }

    /// Forgets the frames so far, so that nothing is drawn until there's another one.
    pub fn stop_showing(&self) {
        self.ask_painter(|painter| painter.scene = None);
    }

    /// The same as `execute`, but doesn't wait for the next frame. Returns the result.
    pub fn ask<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut WgpuRenderBackend<T>) -> R + Send + 'static,
    ) -> R {
        self.ask_painter(move |painter| work(&mut painter.backend))
    }

    fn ask_painter<R: Send + 'static>(
        &self,
        question: impl FnOnce(&mut Painter<T>) -> R + Send + 'static,
    ) -> R {
        let (answer, received_answer) = sync_channel(1);
        self.send(move |painter| {
            painter.catch_up();
            let _ = answer.send(question(painter));
        });
        counts::measure(counts::Step::Answer, || received_answer.recv())
            .expect("the drawing thread answers unless it has panicked")
    }

    fn send(&self, job: impl FnOnce(&mut Painter<T>) + Send + 'static) {
        self.jobs
            .as_ref()
            .expect("only taken when this is dropped")
            .send(Box::new(job))
            .unwrap_or_else(|_| panic!("the drawing thread has panicked"));
    }
}

impl ThreadedRenderBackend<SwapChainTarget> {
    /// # Safety
    /// See [`wgpu::SurfaceTargetUnsafe`]. What was drawn on so far isn't needed any more after this.
    pub unsafe fn recreate_surface_unsafe(
        &mut self,
        window: wgpu::SurfaceTargetUnsafe,
        size: (u32, u32),
    ) -> Result<(), Error> {
        let descriptors = self.resources.descriptors();
        let surface = unsafe { descriptors.wgpu_instance.create_surface_unsafe(window)? };
        let target = SwapChainTarget::new(surface, &descriptors.adapter, size, &descriptors.device);
        self.ask_painter(move |painter| {
            painter.backend.set_target(target);
            painter.has_screen = true;
        });
        Ok(())
    }
}

impl ThreadedRenderBackend<TextureTarget> {
    pub fn capture_frame(&self) -> Option<image::RgbaImage> {
        self.ask(|backend| backend.capture_frame())
    }
}

impl<T: RenderTarget> Drop for ThreadedRenderBackend<T> {
    fn drop(&mut self) {
        // What the movie is drawn on may go away after this. If the thread has panicked, there's no
        // need to stop it.
        if let Some(jobs) = self.jobs.take() {
            let _ = jobs.send(Box::new(|painter| painter.is_done = true));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl<T: RenderTarget> RenderBackend for ThreadedRenderBackend<T> {
    fn viewport_dimensions(&self) -> ViewportDimensions {
        self.dimensions
    }

    fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions) {
        // The other side limits these as well.
        let max_size = self.resources.descriptors().limits.max_texture_dimension_2d;
        let dimensions = ViewportDimensions {
            width: dimensions.width.clamp(1, max_size),
            height: dimensions.height.clamp(1, max_size),
            scale_factor: dimensions.scale_factor,
        };
        // It takes a while to prepare for another size, and only this side needs the scale.
        if (dimensions.width, dimensions.height) != (self.dimensions.width, self.dimensions.height)
        {
            self.execute(move |backend| backend.set_viewport_dimensions(dimensions));
        }
        self.dimensions = dimensions;
    }

    fn register_shape(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
    ) -> ShapeHandle {
        self.resources.register_shape(shape, bitmap_source)
    }

    fn register_shape_with_scale(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
        scale: f32,
    ) -> ShapeHandle {
        self.resources
            .register_shape_with_scale(shape, bitmap_source, scale)
    }

    fn render_offscreen(
        &mut self,
        handle: BitmapHandle,
        commands: CommandList,
        quality: StageQuality,
        bounds: PixelRegion,
    ) -> Option<Box<dyn SyncHandle>> {
        let pixels = PendingPixels::default();
        let carried = Carried((handle, commands, pixels.clone()));
        self.execute(move |backend| {
            let (handle, commands, pixels) = carried.unpack();
            pixels.set(backend.render_offscreen(handle, commands, quality, bounds));
        });
        Some(Box::new(pixels))
    }

    fn apply_filter(
        &mut self,
        source: BitmapHandle,
        source_point: (u32, u32),
        source_size: (u32, u32),
        destination: BitmapHandle,
        dest_point: (i32, i32),
        filter: Filter,
    ) -> Option<Box<dyn SyncHandle>> {
        let pixels = PendingPixels::default();
        let carried = Carried((source, destination, without_object(filter), pixels.clone()));
        self.execute(move |backend| {
            let (source, destination, filter, pixels) = carried.unpack();
            pixels.set(backend.apply_filter(
                source,
                source_point,
                source_size,
                destination,
                dest_point,
                filter,
            ));
        });
        Some(Box::new(pixels))
    }

    fn is_filter_supported(&self, filter: &Filter) -> bool {
        self.resources.is_filter_supported(filter)
    }

    fn is_offscreen_supported(&self) -> bool {
        self.resources.is_offscreen_supported()
    }

    fn submit_frame(
        &mut self,
        clear: Color,
        commands: CommandList,
        mut cache_entries: Vec<BitmapCacheEntry>,
    ) {
        for entry in &mut cache_entries {
            entry.filters = std::mem::take(&mut entry.filters)
                .into_iter()
                .map(without_object)
                .collect();
        }
        counts::measure(counts::Step::Queue, || self.waiting_frames.send(()))
            .expect("the drawing thread doesn't end before this");
        self.frames += 1;
        let (frame, has_refresher, timing) = (self.frames, self.has_refresher, self.timing);
        let carried = Carried((commands, cache_entries));
        self.send(move |painter| {
            let (commands, cache_entries) = carried.unpack();
            if has_refresher {
                let scene = Scene {
                    clear,
                    has_motion: commands.has_motion(),
                    commands,
                    cache_entries,
                    frame,
                    is_awaited: false,
                    start: Instant::now(),
                    duration: Duration::ZERO,
                    drawn_progress: None,
                };
                painter.add_scene(scene, timing);
            } else {
                painter.catch_up();
                painter.draw(clear, commands, cache_entries, frame);
            }
            let _ = painter.waiting_frames.try_recv();
        });
    }

    fn create_empty_texture(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Result<BitmapHandle, BitmapError> {
        self.resources.create_empty_texture(width, height)
    }

    fn register_bitmap(&mut self, bitmap: Bitmap<'_>) -> Result<BitmapHandle, BitmapError> {
        self.resources.register_bitmap(bitmap)
    }

    fn update_texture(
        &mut self,
        handle: &BitmapHandle,
        bitmap: Bitmap<'_>,
        region: PixelRegion,
    ) -> Result<(), BitmapError> {
        let Some((bitmap, region)) = self.resources.prepare_update(bitmap, region) else {
            return Ok(());
        };
        // There can be a lot more in a bitmap than what has changed.
        let (row_start, row_length) = (4 * region.x_min as usize, 4 * region.width() as usize);
        let mut pixels = Vec::with_capacity(row_length * region.height() as usize);
        for y in region.y_min..region.y_max {
            let start = 4 * (y * bitmap.width()) as usize + row_start;
            pixels.extend_from_slice(&bitmap.data()[start..start + row_length]);
        }
        let carried = Carried(handle.clone());
        self.execute(move |backend| {
            backend.write_pixels(&carried.unpack(), &pixels, row_length as u32, region);
        });
        Ok(())
    }

    fn create_context3d(
        &mut self,
        profile: Context3DProfile,
    ) -> Result<Box<dyn Context3D>, BitmapError> {
        self.resources.create_context3d(profile)
    }

    fn debug_info(&self) -> Cow<'static, str> {
        Cow::Owned(self.debug_info.clone())
    }

    fn name(&self) -> &'static str {
        self.resources.name()
    }

    fn set_quality(&mut self, quality: StageQuality) {
        self.execute(move |backend| backend.set_quality(quality));
    }

    fn compile_pixelbender_shader(
        &mut self,
        shader: PixelBenderShader,
    ) -> Result<PixelBenderShaderHandle, BitmapError> {
        self.resources.compile_pixelbender_shader(shader)
    }

    fn run_pixelbender_shader(
        &mut self,
        handle: PixelBenderShaderHandle,
        arguments: &[PixelBenderShaderArgument],
        target: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, BitmapError> {
        let arguments: Vec<_> = arguments.iter().map(to_owned).collect();
        let target = match target {
            PixelBenderTarget::Bitmap(handle) => PixelBenderTarget::Bitmap(handle.clone()),
            PixelBenderTarget::Bytes { width, height } => PixelBenderTarget::Bytes {
                width: *width,
                height: *height,
            },
        };
        let carried = Carried((handle, arguments, target));
        let output = self.ask(move |backend| {
            let (handle, arguments, target) = carried.unpack();
            Carried(backend.run_pixelbender_shader(handle, &arguments, &target))
        });
        output.unpack().map(|output| match output {
            PixelBenderOutput::Bitmap(handle) => {
                let pixels = PendingPixels::default();
                pixels.set(Some(handle));
                PixelBenderOutput::Bitmap(Box::new(pixels))
            }
            output => output,
        })
    }

    fn resolve_sync_handle(
        &mut self,
        handle: Box<dyn SyncHandle>,
        with_rgba: RgbaBufRead,
    ) -> Result<(), BitmapError> {
        let pixels = Box::<dyn Any>::downcast::<PendingPixels>(handle)
            .expect("all handles that the movie gets are made here");
        let carried = Carried(pixels);
        let answer = self.ask(move |backend| {
            // This is the first time that anyone wants to have them, since each handle is only
            // resolved once. The thread has already drawn them, as it takes one job after another.
            let handle = carried.unpack().take().expect("drawn by now");
            let mut copy = (vec![], 0);
            let result = backend.resolve_sync_handle(
                handle,
                Box::new(|rgba, buffer_width| copy = (rgba.to_vec(), buffer_width)),
            );
            Carried(result.map(|()| copy))
        });
        let (rgba, buffer_width) = answer.unpack()?;
        with_rgba(&rgba, buffer_width);
        Ok(())
    }
}
