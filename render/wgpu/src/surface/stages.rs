//! Decides which draws and blends can share a render pass.

use crate::surface::bounds::Bounds;
use crate::surface::buffers::{ChunkBufferBuilder, ChunkBuffers};
use crate::surface::chunk::{Chunk, DrawCommand};
use crate::surface::mask::MaskState;
use ruffle_render::bitmap::PixelRegion;

/// A number of draws that take place in one render pass, unless their data exceeds the buffers.
struct Stage {
    finished: Vec<Chunk>,
    blend_regions: Vec<PixelRegion>,
    draws: Vec<DrawCommand>,
    needs_stencil: bool,
    buffer_builder: ChunkBufferBuilder,

    /// Where something has been drawn. This isn't kept for the first stage, as it doesn't make a
    /// difference there.
    areas: Vec<PixelRegion>,

    /// What the last draw is limited to.
    scissor: PixelRegion,
}

/// Distributes draws among stages.
///
/// Blends that need a copy of what is below them can only follow on a render pass that has drawn
/// it. If each of them started a new pass, this would take most of the time on GPUs that render in
/// tiles, as those have to store and load the whole surface for it. So instead, everything goes to
/// the earliest stage that has all below it done. This way, the blends that don't overlap with each
/// other end up in the same stage, no matter how much is drawn elsewhere in the meantime.
pub struct Stages {
    limits: wgpu::Limits,
    surface: PixelRegion,
    stages: Vec<Stage>,

    /// Nothing can be added to stages before this one.
    first_open: usize,
}

fn overlap(a: &PixelRegion, b: &PixelRegion) -> bool {
    a.x_min < b.x_max && b.x_min < a.x_max && a.y_min < b.y_max && b.y_min < a.y_max
}

fn contains(outer: &PixelRegion, inner: &PixelRegion) -> bool {
    outer.x_min <= inner.x_min
        && outer.y_min <= inner.y_min
        && outer.x_max >= inner.x_max
        && outer.y_max >= inner.y_max
}

/// Copies of small regions take less time than getting ready for them, so those that are close to
/// each other are copied together.
fn merge_regions(regions: Vec<PixelRegion>) -> Vec<PixelRegion> {
    /// About how many more pixels could be copied in the time that another copy takes to start.
    const MAX_EXCESS: u32 = 1 << 15;

    let area = |region: &PixelRegion| region.width() * region.height();
    let mut result: Vec<PixelRegion> = vec![];
    for region in regions {
        let excess_with = |other: &PixelRegion| {
            let mut both = *other;
            both.union(region);
            area(&both).saturating_sub(area(other) + area(&region))
        };
        match result.iter_mut().min_by_key(|other| excess_with(other)) {
            Some(closest) if excess_with(closest) <= MAX_EXCESS => closest.union(region),
            _ => result.push(region),
        }
    }
    result
}

impl Stages {
    pub fn new(
        chunk_buffers: &ChunkBuffers,
        limits: &wgpu::Limits,
        width: u32,
        height: u32,
    ) -> Self {
        let mut result = Self {
            limits: limits.clone(),
            surface: PixelRegion::for_whole_size(width, height),
            stages: vec![],
            first_open: 0,
        };
        result.add_stage(chunk_buffers);
        result
    }

    fn add_stage(&mut self, chunk_buffers: &ChunkBuffers) {
        self.stages.push(Stage {
            finished: vec![],
            blend_regions: vec![],
            draws: vec![],
            needs_stencil: false,
            buffer_builder: ChunkBufferBuilder::new(chunk_buffers, &self.limits),
            areas: vec![],
            scissor: self.surface,
        });
    }

    pub fn last(&self) -> usize {
        self.stages.len() - 1
    }

    /// The stage for a draw within the given bounds. `last_only` is for when the order in relation
    /// to all previous draws matters.
    pub fn stage_for_draw(&mut self, bounds: Bounds, last_only: bool) -> usize {
        // As long as there are no blends, there's nothing to keep track of.
        if self.stages.len() == 1 {
            return 0;
        }
        // Casts saturate, so this also works for infinite bounds.
        let area = PixelRegion {
            x_min: bounds.x_min.floor() as u32,
            y_min: bounds.y_min.floor() as u32,
            x_max: bounds.x_max.ceil() as u32,
            y_max: bounds.y_max.ceil() as u32,
        };
        let stage = if last_only {
            self.last()
        } else {
            self.first_stage_for(&area)
        };
        self.mark(area, stage);
        stage
    }

    /// The stage for a blend of the given region, which gets a copy of what is below.
    pub fn stage_for_blend(
        &mut self,
        chunk_buffers: &ChunkBuffers,
        region: PixelRegion,
        last_only: bool,
    ) -> usize {
        let below = if last_only {
            self.last()
        } else {
            self.first_stage_for(&region)
        };
        let stage = below + 1;
        if stage > self.last() {
            self.add_stage(chunk_buffers);
        }
        if last_only {
            self.first_open = stage;
        }
        self.mark(region, stage);
        self.stages[stage].blend_regions.push(region);
        stage
    }

    fn first_stage_for(&self, area: &PixelRegion) -> usize {
        let has_drawn_there = |stage: &usize| {
            let areas = &self.stages[*stage].areas;
            areas.iter().any(|other| overlap(other, area))
        };
        (self.first_open + 1..self.stages.len())
            .rev()
            .find(has_drawn_there)
            .unwrap_or(self.first_open)
    }

    fn mark(&mut self, area: PixelRegion, stage: usize) {
        /// More than this would take too long to go through each time.
        const MAX_AREAS: usize = 200;

        if stage == 0 {
            return;
        }
        let areas = &mut self.stages[stage].areas;
        if areas
            .iter()
            .rev()
            .take(8)
            .any(|other| contains(other, &area))
        {
            return;
        }
        let is_full = areas.len() >= MAX_AREAS;
        match areas.last_mut() {
            Some(last) if is_full => last.union(area),
            _ => areas.push(area),
        }
    }

    pub fn buffer_builder(&mut self, stage: usize) -> &mut ChunkBufferBuilder {
        &mut self.stages[stage].buffer_builder
    }

    /// Continues the stage with a new chunk, after the buffers of the current one are full.
    pub fn start_chunk(&mut self, stage: usize, chunk_buffers: &ChunkBuffers) {
        self.reset_scissor(stage);
        let buffer_builder = ChunkBufferBuilder::new(chunk_buffers, &self.limits);
        let stage = &mut self.stages[stage];
        let chunk = Chunk::Draw {
            blend_regions: merge_regions(std::mem::take(&mut stage.blend_regions)),
            chunk: std::mem::take(&mut stage.draws),
            needs_stencil: stage.needs_stencil,
            chunk_buffer_builder: std::mem::replace(&mut stage.buffer_builder, buffer_builder),
        };
        stage.finished.push(chunk);
    }

    /// To be called at the end of a render pass. With OpenGL, wgpu would otherwise only resolve the
    /// multisampled texture within the last scissor rectangle.
    fn reset_scissor(&mut self, stage: usize) {
        if self.stages[stage].scissor != self.surface {
            self.stages[stage].scissor = self.surface;
            self.push(stage, DrawCommand::SetScissor(self.surface));
        }
    }

    pub fn push_mask_state(&mut self, stage: usize, mask_state: MaskState) {
        self.stages[stage].needs_stencil = true;
        self.push(stage, DrawCommand::SetMask(mask_state));
    }

    /// Adds a draw. `scissor` is the part of the surface that it's limited to, if any.
    pub fn push_draw(&mut self, stage: usize, command: DrawCommand, scissor: Option<PixelRegion>) {
        let scissor = scissor.unwrap_or(self.surface);
        if self.stages[stage].scissor != scissor {
            self.stages[stage].scissor = scissor;
            self.push(stage, DrawCommand::SetScissor(scissor));
        }
        self.push(stage, command);
    }

    fn push(&mut self, stage: usize, command: DrawCommand) {
        let stage = &mut self.stages[stage];
        if let Some(existing) = stage.draws.last_mut()
            && existing.try_merge(&command)
        {
            return;
        }
        stage.draws.push(command);
    }

    pub fn finish(mut self) -> impl Iterator<Item = Chunk> {
        for stage in 0..self.stages.len() {
            self.reset_scissor(stage);
        }
        self.stages.into_iter().flat_map(|mut stage| {
            if !stage.draws.is_empty() {
                stage.finished.push(Chunk::Draw {
                    blend_regions: merge_regions(stage.blend_regions),
                    chunk: stage.draws,
                    needs_stencil: stage.needs_stencil,
                    chunk_buffer_builder: stage.buffer_builder,
                });
            }
            stage.finished
        })
    }
}
