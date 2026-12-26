use crate::backend::RenderTargetMode;
use crate::blend::BlendType;
use crate::blend::{ComplexBlend, TrivialBlend};
use crate::buffer_pool::TexturePool;
use crate::mesh::{DrawType, Mesh, as_mesh};
use crate::surface::Surface;
use crate::surface::bounds::{Bounds, MaskBounds, bounds_of, needs_whole_surface};
use crate::surface::buffers::{ChunkBuffers, DrawOffsets, DrawVertices};
use crate::surface::chunk::{Chunk, ChunkBlendMode, DrawCommand};
use crate::surface::mask::{MaskMode, MaskState, MaskType, PendingMask};
use crate::surface::merging::merge_blends;
use crate::surface::stages::Stages;
use crate::surface::target::{CommandTarget, PoolOrArcTexture};
use crate::{Descriptors, PosUvVertex, as_texture};
use ruffle_render::backend::ShapeHandle;
use ruffle_render::bitmap::{BitmapHandle, PixelRegion, PixelSnapping};
use ruffle_render::commands::{Command, CommandHandler, CommandList, RenderBlendMode};
use ruffle_render::lines::{emulate_line, emulate_line_rect};
use ruffle_render::matrix::Matrix;
use ruffle_render::quality::StageQuality;
use ruffle_render::transform::Transform;
use std::mem;
use swf::{BlendMode, Color, ColorTransform, Twips};
use wgpu::Backend;
use wgpu_profiler::Scope;

#[derive(Copy, Clone)]
pub enum LayerRef<'a> {
    None,
    Current,
    Parent(&'a CommandTarget),
}

/// Replaces every blend with a RenderBitmap, with the subcommands rendered out to a temporary texture
/// Blends that involve a layer or a shader will be their own item, but every other draw will be chunked together
#[expect(clippy::too_many_arguments)]
pub fn chunk_blends<'encoder, 'global: 'encoder>(
    commands: CommandList,
    descriptors: &'encoder Descriptors,
    staging_belt: &'encoder mut wgpu::util::StagingBelt,
    chunk_buffers: &'encoder mut ChunkBuffers,
    draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
    meshes: &'encoder Vec<Mesh>,
    quality: StageQuality,
    target: &'encoder CommandTarget,
    origin: (i32, i32),
    nearest_layer: LayerRef<'encoder>,
    texture_pool: &'encoder mut TexturePool,
) -> Vec<Chunk> {
    WgpuCommandHandler::new(
        descriptors,
        staging_belt,
        chunk_buffers,
        draw_encoder,
        meshes,
        quality,
        target,
        origin,
        nearest_layer,
        texture_pool,
    )
    .chunk_blends(commands)
}

struct WgpuCommandHandler<'encoder, 'global: 'encoder> {
    descriptors: &'encoder Descriptors,
    quality: StageQuality,
    target: &'encoder CommandTarget,
    origin: (i32, i32),
    nearest_layer: LayerRef<'encoder>,
    meshes: &'encoder Vec<Mesh>,
    staging_belt: &'encoder mut wgpu::util::StagingBelt,
    chunk_buffers: &'encoder mut ChunkBuffers,
    draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
    texture_pool: &'encoder mut TexturePool,
    emulate_lines: bool,

    result: Vec<Chunk>,
    stages: Stages,
    mask_state: MaskState,
    mask_bounds: MaskBounds,

    /// The types of the masks in use, from the outermost to the innermost.
    mask_types: Vec<MaskType>,

    /// Set from the start of a mask until it turns out what type to use for it.
    pending_mask: Option<PendingMask>,

    /// The rectangular masks in use, each limited to those around it.
    scissors: Vec<PixelRegion>,

    /// Whether the commands are clearing a rectangular mask, which there's no need for.
    skips_draws: bool,
}

/// The contents of a blend.
struct BlendSource<'a> {
    texture: PoolOrArcTexture,
    sampler: &'a wgpu::Sampler,

    /// Puts a square with a size of 1 to where the texture belongs on the surface.
    transform: Transform,
}

impl<'encoder, 'global: 'encoder> WgpuCommandHandler<'encoder, 'global> {
    #[expect(clippy::too_many_arguments)]
    fn new(
        descriptors: &'encoder Descriptors,
        staging_belt: &'encoder mut wgpu::util::StagingBelt,
        chunk_buffers: &'encoder mut ChunkBuffers,
        draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
        meshes: &'encoder Vec<Mesh>,
        quality: StageQuality,
        target: &'encoder CommandTarget,
        origin: (i32, i32),
        nearest_layer: LayerRef<'encoder>,
        texture_pool: &'encoder mut TexturePool,
    ) -> Self {
        let stages = Stages::new(
            chunk_buffers,
            &descriptors.limits,
            target.width(),
            target.height(),
        );

        // DirectX does support drawing lines, but it's very inconsistent.
        // With MSAA, lines have 1.4px thickness, which makes them too thick.
        // Without MSAA, lines have 1px thickness, but their placement is sometimes off.
        let emulate_lines = descriptors.backend == Backend::Dx12;

        Self {
            descriptors,
            quality,
            target,
            origin,
            nearest_layer,
            meshes,
            staging_belt,
            chunk_buffers,
            draw_encoder,
            texture_pool,
            emulate_lines,

            result: vec![],
            stages,
            mask_state: MaskState::empty(),
            mask_bounds: MaskBounds::default(),
            mask_types: vec![],
            pending_mask: None,
            scissors: vec![],
            skips_draws: false,
        }
    }

    /// Replaces every blend with a RenderBitmap, with the subcommands rendered out to a temporary texture
    /// Blends that involve a layer or a shader will be their own item, but every other draw will be chunked together
    fn chunk_blends(&mut self, commands: CommandList) -> Vec<Chunk> {
        merge_blends(commands).execute(self);
        self.finish_stages();
        mem::take(&mut self.result)
    }

    /// Puts everything so far in order, so that nothing that follows can be drawn before it.
    fn finish_stages(&mut self) {
        let stages = Stages::new(
            self.chunk_buffers,
            &self.descriptors.limits,
            self.target.width(),
            self.target.height(),
        );
        let stages = mem::replace(&mut self.stages, stages);
        self.result.extend(stages.finish());
    }

    fn push_mask_state(&mut self) {
        let stage = self.stages.last();
        self.stages.push_mask_state(stage, self.mask_state);
    }

    /// Has to be called ahead of anything that rules out that the pending mask is a rectangle.
    fn use_stencil_for_pending_mask(&mut self) {
        let Some(mask) = self.pending_mask.take() else {
            return;
        };
        self.mask_state.push_mask();
        self.push_mask_state();
        if let PendingMask::Rectangle(color, matrix) = mask {
            self.draw_rect_on_surface(color, matrix);
        }
    }

    fn is_drawing_mask(&self) -> bool {
        self.pending_mask.is_some()
            || self.skips_draws
            || matches!(
                self.mask_state.mode,
                MaskMode::DrawMaskStencil | MaskMode::ClearMaskStencil
            )
    }

    /// Draws something that is part of a mask, where all that matters is its shape.
    fn draw_mask(&mut self, mut commands: CommandList) {
        // Masks can't have masks themselves.
        let mut nested_masks = 0;
        commands.commands.retain(|command| match command {
            Command::PushMask | Command::DeactivateMask => {
                nested_masks += 1;
                false
            }
            Command::ActivateMask | Command::PopMask => {
                nested_masks -= 1;
                false
            }
            _ => nested_masks == 0,
        });
        commands.execute(self);
    }

    /// Masks in the stencil have to be drawn, used and cleared in this order. So as long as there
    /// is one, all draws go to the last stage.
    fn has_mask(&self) -> bool {
        self.mask_state.mode != MaskMode::NoMask
    }

    /// From the coordinates of the commands to those of the surface.
    fn place(&self, matrix: &mut Matrix) {
        matrix.tx -= Twips::from_pixels_i32(self.origin.0);
        matrix.ty -= Twips::from_pixels_i32(self.origin.1);
    }

    /// The part of the given bounds that can be seen, or `None` if there isn't any.
    fn visible(&mut self, bounds: Bounds) -> Option<Bounds> {
        let surface = Bounds::of_size(self.target.width() as f32, self.target.height() as f32);
        let visible = bounds
            .intersection(surface)
            .intersection(self.mask_bounds.visible());
        if visible.is_empty() {
            return None;
        }
        self.mask_bounds.draw(visible);
        Some(visible)
    }

    /// Where to draw something with the given bounds, or `None` if it can't be seen.
    fn stage_for(&mut self, bounds: Bounds) -> Option<usize> {
        if self.skips_draws {
            return None;
        }
        self.use_stencil_for_pending_mask();
        let bounds = self.visible(bounds)?;
        Some(self.stages.stage_for_draw(bounds, self.has_mask()))
    }

    fn add_to_stage(
        &mut self,
        stage: usize,
        transform: &Transform,
        instance: &mut Option<u32>,
        vertices: DrawVertices,
        command_builder: impl FnOnce(DrawOffsets) -> DrawCommand,
    ) {
        let builder = self.stages.buffer_builder(stage);
        let result = match *instance {
            Some(existing) => Ok(existing),
            None => builder.add_transform(transform),
        };
        let result = match result {
            Ok(new_instance) => {
                *instance = Some(new_instance);
                builder.add_draw(&self.descriptors.quad, new_instance, vertices)
            }
            Err(e) => Err((e, vertices)),
        };

        match result {
            Ok(offsets) => {
                let scissor = self.scissors.last().copied();
                self.stages
                    .push_draw(stage, command_builder(offsets), scissor);
            }
            Err((_, vertices)) => {
                self.stages.start_chunk(stage, self.chunk_buffers);
                // The transform may already have been written to the old builder, but it's not valid
                // in the new one - so we must write it again.
                let builder = self.stages.buffer_builder(stage);
                let new_instance = builder
                    .add_transform(transform)
                    .expect("Buffer must be able to fit a new transform, it was just emptied");
                *instance = Some(new_instance);
                let offsets = builder
                    .add_draw(&self.descriptors.quad, new_instance, vertices)
                    .expect("Buffer must be able to fit a new thing, it was just emptied");
                let scissor = self.scissors.last().copied();
                self.stages
                    .push_draw(stage, command_builder(offsets), scissor);
            }
        }
    }

    /// The same as `draw_rect`, except that the matrix is in the coordinates of the surface.
    fn draw_rect_on_surface(&mut self, color: Color, matrix: Matrix) {
        let Some(stage) = self.stage_for(Bounds::UNIT.multiplied(&matrix)) else {
            return;
        };
        self.add_to_stage(
            stage,
            &Transform {
                matrix,
                tz: 0.0,
                color_transform: ColorTransform::multiply_from(color),
                perspective_projection: None,
            },
            &mut None,
            DrawVertices::PosColorQuad,
            |draw_offsets| DrawCommand::DrawColor { draw_offsets },
        );
    }

    /// The pixels that a bitmap is drawn to. Unlike shapes, these don't have lines that could go beyond
    /// their edges, so those next to each other don't overlap.
    fn bounds_of_bitmap(&self, transform: &Transform) -> Bounds {
        /// For how exact the graphics processor is.
        const TOLERANCE: f32 = 0.01;

        if transform.tz != 0.0 || transform.perspective_projection.is_some() {
            return Bounds::EVERYTHING;
        }
        let bounds = Bounds::UNIT.multiplied_exactly(&transform.matrix);
        // A pixel is only covered if its center is. With multisampling, any part of it will do.
        let rest = if self.target.sample_count() == 1 {
            0.5
        } else {
            0.0
        };
        Bounds {
            x_min: (bounds.x_min - TOLERANCE + rest).floor(),
            y_min: (bounds.y_min - TOLERANCE + rest).floor(),
            x_max: (bounds.x_max + TOLERANCE - rest).ceil(),
            y_max: (bounds.y_max + TOLERANCE - rest).ceil(),
        }
    }

    /// Draws to a new texture that covers at least the given part of this surface.
    fn draw_to_texture(
        &mut self,
        commands: CommandList,
        bounds: Bounds,
        nearest_layer: LayerRef<'_>,
        clear_color: wgpu::Color,
    ) -> BlendSource<'encoder> {
        let (x, width) = texture_extent(bounds.x_min, bounds.x_max, self.target.width());
        let (y, height) = texture_extent(bounds.y_min, bounds.y_max, self.target.height());
        let surface = Surface::new(
            self.descriptors,
            self.quality,
            width,
            height,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let target = surface.draw_commands(
            RenderTargetMode::FreshWithColor(clear_color),
            self.descriptors,
            self.meshes,
            commands,
            self.staging_belt,
            self.chunk_buffers,
            self.draw_encoder,
            nearest_layer,
            self.texture_pool,
            (self.origin.0 + x, self.origin.1 + y),
        );
        target.ensure_cleared(self.draw_encoder);
        BlendSource {
            texture: target.take_color_texture(),
            sampler: self.descriptors.bitmap_samplers.get_sampler(false, false),
            transform: Transform {
                matrix: Matrix {
                    tx: Twips::from_pixels_i32(x),
                    ty: Twips::from_pixels_i32(y),
                    ..Matrix::scale(width as f32, height as f32)
                },
                ..Default::default()
            },
        }
    }

    /// The bitmap, if there is nothing else in a blend and its shader can deal with that directly.
    ///
    /// Drawing it to a texture of its own first is expensive, above all for the graphics processors
    /// of phones.
    fn bitmap_to_blend(
        &self,
        commands: &CommandList,
        blend_type: &BlendType,
    ) -> Option<BlendSource<'encoder>> {
        let [
            Command::RenderBitmap {
                bitmap,
                transform,
                smoothing,
                pixel_snapping,
                region,
            },
        ] = commands.commands.as_slice()
        else {
            return None;
        };
        let texture = as_texture(bitmap);
        let size = texture.texture.size();
        if !matches!(blend_type, BlendType::Complex(_))
            || blend_type.uses_layer()
            || *region != PixelRegion::for_whole_size(size.width, size.height)
        {
            return None;
        }

        let mut transform = transform.clone();
        self.place(&mut transform.matrix);
        pixel_snapping.apply(&mut transform.matrix);
        transform.matrix *= Matrix::scale(size.width as f32, size.height as f32);
        Some(BlendSource {
            texture: PoolOrArcTexture::Manual((texture.texture.clone(), texture.view.clone())),
            sampler: self
                .descriptors
                .bitmap_samplers
                .get_sampler(false, *smoothing),
            transform,
        })
    }

    fn draw_bitmap(
        &mut self,
        bitmap: BitmapHandle,
        mut transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
        blend_mode: TrivialBlend,
    ) {
        let texture = as_texture(&bitmap);

        self.place(&mut transform.matrix);
        pixel_snapping.apply(&mut transform.matrix);
        transform.matrix *= Matrix::scale(region.width() as f32, region.height() as f32);
        let Some(stage) = self.stage_for(self.bounds_of_bitmap(&transform)) else {
            return;
        };

        let binds = texture.bind_group(
            false,
            smoothing,
            &self.descriptors.device,
            &self.descriptors.bind_layouts.bitmap,
            bitmap.clone(),
            &self.descriptors.bitmap_samplers,
        );

        let command_builder = |draw_offsets| DrawCommand::RenderTexture {
            _texture: Some(PoolOrArcTexture::Manual((
                texture.texture.clone(),
                texture.view.clone(),
            ))),
            binds: binds.bind_group.clone(),
            draw_offsets,
            blend_mode,
            render_stage3d: false,
        };

        let texture_width = texture.texture.width();
        let texture_height = texture.texture.height();

        if region.x_min == 0
            && region.y_min == 0
            && region.width() == texture_width
            && region.height() == texture_height
        {
            // Special case "full texture" so that we can merge subsequent draw calls
            self.add_to_stage(
                stage,
                &transform,
                &mut None,
                DrawVertices::PosUvQuad,
                command_builder,
            );
        } else {
            let (u0, u1, v0, v1) = (
                region.x_min as f32 / texture_width as f32,
                region.x_max as f32 / texture_width as f32,
                region.y_min as f32 / texture_height as f32,
                region.y_max as f32 / texture_height as f32,
            );
            let vertices = &[
                PosUvVertex::new(0.0, 0.0, u0, v0, 1.0),
                PosUvVertex::new(1.0, 0.0, u1, v0, 1.0),
                PosUvVertex::new(1.0, 1.0, u1, v1, 1.0),
                PosUvVertex::new(0.0, 1.0, u0, v1, 1.0),
            ];
            self.add_to_stage(
                stage,
                &transform,
                &mut None,
                DrawVertices::CustomPosUvQuad(bytemuck::cast_slice(vertices)),
                command_builder,
            );
        };
    }
}

/// The start and size of a texture for the given range, which lies within the surface.
///
/// There can be many blends, whose bounds change all the time. So that they can use the textures of
/// earlier ones, this only returns a small number of different sizes.
fn texture_extent(min: f32, max: f32, surface_size: u32) -> (i32, u32) {
    const MIN_SIZE: u32 = 64;

    let start = min.floor() as u32;
    let size = (max.ceil() as u32 - start)
        .max(MIN_SIZE)
        .next_power_of_two();
    if size < surface_size {
        (start as i32, size)
    } else {
        (0, surface_size)
    }
}

impl CommandHandler for WgpuCommandHandler<'_, '_> {
    fn blend(&mut self, mut commands: CommandList, blend_mode: RenderBlendMode) {
        if self.is_drawing_mask() {
            self.draw_mask(commands);
            return;
        }

        let target_layer = if let RenderBlendMode::Builtin(BlendMode::Layer) = &blend_mode {
            LayerRef::Current
        } else {
            self.nearest_layer
        };
        let needs_whole_surface = needs_whole_surface(&blend_mode);
        let blend_type = BlendType::from(blend_mode);
        let bitmap = self.bitmap_to_blend(&commands, &blend_type);
        let bounds = if let Some(bitmap) = &bitmap {
            self.bounds_of_bitmap(&bitmap.transform)
        } else if needs_whole_surface {
            Bounds::EVERYTHING
        } else {
            let mut bounds = bounds_of(&commands);
            bounds.x_min -= self.origin.0 as f32;
            bounds.x_max -= self.origin.0 as f32;
            bounds.y_min -= self.origin.1 as f32;
            bounds.y_max -= self.origin.1 as f32;
            bounds
        };
        let Some(bounds) = self.visible(bounds) else {
            return;
        };

        // We currently do not support shader blends in masks. In order not to
        // break other parts of the scene, we just fall back to a normal blend.
        //
        // TODO Add support for shader blends in masks.
        let is_shader_blend_in_mask =
            !self.mask_types.is_empty() && matches!(blend_type, BlendType::Shader(_));
        let blend_type = match blend_type {
            _ if is_shader_blend_in_mask => BlendType::Trivial(TrivialBlend::Normal),
            BlendType::Complex(ComplexBlend::Multiply) if self.target.is_opaque() => {
                BlendType::Trivial(TrivialBlend::MultiplyOpaque)
            }
            blend_type => blend_type,
        };

        // A single bitmap doesn't overlap with itself, so there's no need to draw it separately.
        if let BlendType::Trivial(blend_mode) = blend_type
            && let [Command::RenderBitmap { .. }] = commands.commands.as_slice()
            && let Some(Command::RenderBitmap {
                bitmap,
                transform,
                smoothing,
                pixel_snapping,
                region,
            }) = commands.commands.pop()
        {
            self.draw_bitmap(
                bitmap,
                transform,
                smoothing,
                pixel_snapping,
                region,
                blend_mode,
            );
            return;
        }

        // With an opaque background, some of them turn into simpler ones.
        let bitmap = bitmap.filter(|_| matches!(blend_type, BlendType::Complex(_)));
        let source = match bitmap {
            Some(source) => source,
            None => {
                self.draw_to_texture(commands, bounds, target_layer, blend_type.default_color())
            }
        };

        match blend_type {
            BlendType::Trivial(blend_mode) => {
                let bind_group =
                    self.descriptors
                        .device
                        .create_bind_group(&wgpu::BindGroupDescriptor {
                            layout: &self.descriptors.bind_layouts.bitmap,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: wgpu::BindingResource::TextureView(
                                        source.texture.view(),
                                    ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::Sampler(source.sampler),
                                },
                            ],
                            label: None,
                        });
                let stage = self.stages.stage_for_draw(bounds, self.has_mask());
                self.add_to_stage(
                    stage,
                    &source.transform,
                    &mut None,
                    DrawVertices::PosUvQuad,
                    |draw_offsets| DrawCommand::RenderTexture {
                        _texture: Some(source.texture),
                        binds: bind_group,
                        draw_offsets,
                        blend_mode,
                        render_stage3d: false,
                    },
                );
            }
            BlendType::Complex(blend_mode) if !blend_type.uses_layer() => {
                let blend_buffer = self
                    .target
                    .blend_buffer(self.descriptors, self.texture_pool);
                let bind_group =
                    self.descriptors
                        .device
                        .create_bind_group(&wgpu::BindGroupDescriptor {
                            label: create_debug_label!("Complex blend binds {:?}", blend_mode)
                                .as_deref(),
                            layout: &self.descriptors.bind_layouts.blend,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: wgpu::BindingResource::TextureView(
                                        blend_buffer.view(),
                                    ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::TextureView(
                                        source.texture.view(),
                                    ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: wgpu::BindingResource::Sampler(source.sampler),
                                },
                            ],
                        });

                let mut region = PixelRegion::encompassing_pixels(
                    (bounds.x_min.floor() as u32, bounds.y_min.floor() as u32),
                    (bounds.x_max.ceil() as u32, bounds.y_max.ceil() as u32),
                );
                region.clamp(self.target.width(), self.target.height());
                let has_mask = self.has_mask();
                let stage = self
                    .stages
                    .stage_for_blend(self.chunk_buffers, region, has_mask);
                if has_mask {
                    self.push_mask_state();
                }
                self.add_to_stage(
                    stage,
                    &source.transform,
                    &mut None,
                    DrawVertices::PosQuad,
                    |draw_offsets| DrawCommand::Blend {
                        _texture: source.texture,
                        binds: bind_group,
                        blend_mode,
                        draw_offsets,
                    },
                );
            }
            blend_type => {
                self.finish_stages();
                let chunk_blend_mode = match blend_type {
                    BlendType::Complex(complex) => ChunkBlendMode::Complex(complex),
                    BlendType::Shader(shader) => ChunkBlendMode::Shader(shader),
                    _ => unreachable!(),
                };
                self.result.push(Chunk::Blend {
                    texture: source.texture,
                    blend_mode: chunk_blend_mode,
                    needs_stencil: self.has_mask(),
                    scissor: self.scissors.last().copied(),
                });
                if self.has_mask() {
                    self.push_mask_state();
                }
            }
        }
    }

    fn render_bitmap(
        &mut self,
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    ) {
        self.draw_bitmap(
            bitmap,
            transform,
            smoothing,
            pixel_snapping,
            region,
            TrivialBlend::Normal,
        );
    }

    fn render_stage3d(&mut self, bitmap: BitmapHandle, mut transform: Transform) {
        self.place(&mut transform.matrix);
        {
            let texture = as_texture(&bitmap);
            transform.matrix *= Matrix::scale(
                texture.texture.width() as f32,
                texture.texture.height() as f32,
            );
        }
        let Some(stage) = self.stage_for(Bounds::UNIT.transformed(&transform)) else {
            return;
        };
        let texture = as_texture(&bitmap);

        let binds = texture.bind_group(
            false,
            false,
            &self.descriptors.device,
            &self.descriptors.bind_layouts.bitmap,
            bitmap.clone(),
            &self.descriptors.bitmap_samplers,
        );
        self.add_to_stage(
            stage,
            &transform,
            &mut None,
            DrawVertices::PosUvQuad,
            |draw_offsets| DrawCommand::RenderTexture {
                _texture: Some(PoolOrArcTexture::Manual((
                    texture.texture.clone(),
                    texture.view.clone(),
                ))),
                draw_offsets,
                blend_mode: TrivialBlend::Normal,
                render_stage3d: true,
                binds: binds.bind_group.clone(),
            },
        );
    }

    fn render_shape(&mut self, shape: ShapeHandle, mut transform: Transform) {
        self.place(&mut transform.matrix);
        let mesh = as_mesh(&shape);
        let Some(stage) = self.stage_for(mesh.bounds.transformed(&transform)) else {
            return;
        };
        let mut instance = None;
        for draw in &mesh.draws {
            let indices = if self.mask_state.mode != MaskMode::DrawMaskStencil
                && self.mask_state.mode != MaskMode::ClearMaskStencil
            {
                draw.indices.clone()
            } else {
                // Omit strokes when drawing a mask stencil.
                draw.mask_indices.clone()
            };
            if indices.is_empty() {
                continue;
            }

            let vertices = DrawVertices::CustomBuffers {
                vertex_buffer: mesh.vertex_buffer.clone(),
                vertex_range: draw.vertices.clone(),
                index_buffer: mesh.index_buffer.clone(),
                indices,
            };
            match &draw.draw_type {
                DrawType::Color => {
                    self.add_to_stage(stage, &transform, &mut instance, vertices, |draw_offsets| {
                        DrawCommand::DrawColor { draw_offsets }
                    });
                }
                DrawType::Gradient { bind_group } => {
                    self.add_to_stage(stage, &transform, &mut instance, vertices, |draw_offsets| {
                        DrawCommand::RenderGradient {
                            bind_group: bind_group.clone(),
                            draw_offsets,
                        }
                    });
                }
                DrawType::Bitmap { binds } => {
                    self.add_to_stage(stage, &transform, &mut instance, vertices, |draw_offsets| {
                        DrawCommand::RenderTexture {
                            _texture: None,
                            binds: binds.bind_group.clone(),
                            blend_mode: TrivialBlend::Normal,
                            render_stage3d: false,
                            draw_offsets,
                        }
                    });
                }
            }
        }
    }

    fn draw_rect(&mut self, color: Color, mut matrix: Matrix) {
        self.place(&mut matrix);
        if let Some(PendingMask::Empty) = self.pending_mask
            && matrix.b == 0.0
            && matrix.c == 0.0
        {
            self.pending_mask = Some(PendingMask::Rectangle(color, matrix));
        } else {
            self.draw_rect_on_surface(color, matrix);
        }
    }

    fn draw_line(&mut self, color: Color, mut matrix: Matrix) {
        if self.emulate_lines {
            let mut cl = CommandList::new();
            emulate_line(&mut cl, color, matrix);
            cl.execute(self);
        } else {
            self.place(&mut matrix);
            matrix.tx += Twips::HALF_PX;
            matrix.ty += Twips::HALF_PX;
            let Some(stage) = self.stage_for(Bounds::UNIT.multiplied(&matrix)) else {
                return;
            };
            self.add_to_stage(
                stage,
                &Transform {
                    matrix,
                    tz: 0.0,
                    color_transform: ColorTransform::multiply_from(color),
                    perspective_projection: None,
                },
                &mut None,
                DrawVertices::Line,
                |draw_offsets| DrawCommand::DrawLine { draw_offsets },
            );
        }
    }

    fn draw_line_rect(&mut self, color: Color, mut matrix: Matrix) {
        if self.emulate_lines {
            let mut cl = CommandList::new();
            emulate_line_rect(&mut cl, color, matrix);
            cl.execute(self);
        } else {
            self.place(&mut matrix);
            matrix.tx += Twips::HALF_PX;
            matrix.ty += Twips::HALF_PX;
            let Some(stage) = self.stage_for(Bounds::UNIT.multiplied(&matrix)) else {
                return;
            };
            self.add_to_stage(
                stage,
                &Transform {
                    matrix,
                    tz: 0.0,
                    color_transform: ColorTransform::multiply_from(color),
                    perspective_projection: None,
                },
                &mut None,
                DrawVertices::RectLine,
                |draw_offsets| DrawCommand::DrawLine { draw_offsets },
            );
        }
    }

    fn push_mask(&mut self) {
        self.pending_mask = Some(PendingMask::Empty);
        self.mask_bounds.push();
    }

    fn activate_mask(&mut self) {
        let mask_type = if let Some(mask) = self.pending_mask.take() {
            // If the mask is empty, there's nothing to see through it.
            let bounds = match mask {
                PendingMask::Empty => Bounds::of_size(0.0, 0.0),
                PendingMask::Rectangle(_, matrix) => Bounds::UNIT.multiplied_exactly(&matrix),
            };
            self.mask_bounds.draw(bounds);
            let outer = self.scissors.last().copied().unwrap_or_else(|| {
                PixelRegion::for_whole_size(self.target.width(), self.target.height())
            });
            self.scissors.push(bounds.covered_pixels(outer));
            MaskType::Scissor
        } else {
            self.mask_state.activate_mask();
            self.push_mask_state();
            MaskType::Stencil
        };
        self.mask_types.push(mask_type);
        self.mask_bounds.activate();
    }

    fn deactivate_mask(&mut self) {
        if let Some(MaskType::Scissor) = self.mask_types.last() {
            self.scissors.pop();
            self.skips_draws = true;
        } else {
            self.mask_state.deactivate_mask();
            self.push_mask_state();
        }
        self.mask_bounds.deactivate();
    }

    fn pop_mask(&mut self) {
        if let Some(MaskType::Scissor) = self.mask_types.pop() {
            self.skips_draws = false;
        } else {
            self.mask_state.pop_mask();
            self.push_mask_state();
        }
        self.mask_bounds.pop();
    }

    fn render_alpha_mask(&mut self, maskee_commands: CommandList, mask_commands: CommandList) {
        if self.is_drawing_mask() {
            self.draw_mask(maskee_commands);
            return;
        }

        let mut bounds = bounds_of(&maskee_commands).intersection(bounds_of(&mask_commands));
        bounds.x_min -= self.origin.0 as f32;
        bounds.x_max -= self.origin.0 as f32;
        bounds.y_min -= self.origin.1 as f32;
        bounds.y_max -= self.origin.1 as f32;
        let Some(bounds) = self.visible(bounds) else {
            return;
        };

        let maskee = self.draw_to_texture(
            maskee_commands,
            bounds,
            LayerRef::None,
            wgpu::Color::TRANSPARENT,
        );
        let mask = self.draw_to_texture(
            mask_commands,
            bounds,
            LayerRef::None,
            wgpu::Color::TRANSPARENT,
        );
        let transform = maskee.transform;
        let (maskee, mask) = (maskee.texture, mask.texture);

        let binds = self
            .descriptors
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                layout: &self.descriptors.bind_layouts.alpha_mask,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(maskee.view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(mask.view()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(
                            self.descriptors.bitmap_samplers.get_sampler(false, false),
                        ),
                    },
                ],
                label: None,
            });

        let stage = self.stages.stage_for_draw(bounds, self.has_mask());
        self.add_to_stage(
            stage,
            &transform,
            &mut None,
            DrawVertices::PosQuad,
            |draw_offsets| DrawCommand::RenderAlphaMask {
                maskee,
                mask,
                binds,
                draw_offsets,
            },
        );
    }
}
