pub mod bounds;
pub mod buffers;
mod chunk;
mod commands;
pub mod mask;
mod merging;
mod stages;
pub mod target;

use crate::backend::RenderTargetMode;
use crate::blend::ComplexBlend;
use crate::buffer_pool::TexturePool;
use crate::counts;
use crate::filters::FilterSource;
use crate::mesh::Mesh;
use crate::pixel_bender::{ShaderMode, run_pixelbender_shader_impl};
use crate::surface::buffers::ChunkBuffers;
pub use crate::surface::commands::LayerRef;
use crate::surface::commands::chunk_blends;
use crate::utils::supported_sample_count;
use crate::utils::{copy_bind_group, run_copy_pipeline};
use crate::{Descriptors, Pipelines};
use chunk::{Chunk, CommandRenderer, DrawCommand, set_scissor};
use ruffle_render::bitmap::PixelRegion;
use ruffle_render::commands::CommandList;
use ruffle_render::pixel_bender_support::{ImageInputTexture, PixelBenderShaderArgument};
use ruffle_render::quality::StageQuality;
use std::sync::Arc;
use target::CommandTarget;
use tracing::instrument;
use wgpu_profiler::Scope;

use crate::surface::mask::MaskState;
use chunk::ChunkBlendMode;

#[derive(Debug)]
pub struct Surface {
    size: wgpu::Extent3d,
    quality: StageQuality,
    sample_count: u32,
    pipelines: Arc<Pipelines>,
    format: wgpu::TextureFormat,
}

impl Surface {
    pub fn new(
        descriptors: &Descriptors,
        quality: StageQuality,
        width: u32,
        height: u32,
        frame_buffer_format: wgpu::TextureFormat,
    ) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let sample_count = supported_sample_count(
            &descriptors.adapter,
            quality.sample_count(),
            frame_buffer_format,
        );
        let pipelines = descriptors.pipelines(sample_count, frame_buffer_format);
        Self {
            size,
            quality,
            sample_count,
            pipelines,
            format: frame_buffer_format,
        }
    }

    #[expect(clippy::too_many_arguments)]
    #[instrument(level = "debug", skip_all)]
    pub fn draw_commands_and_copy_to<'encoder, 'global: 'encoder>(
        &self,
        frame_view: &wgpu::TextureView,
        render_target_mode: RenderTargetMode,
        descriptors: &'global Descriptors,
        staging_belt: &'global mut wgpu::util::StagingBelt,
        chunk_buffers: &'global mut ChunkBuffers,
        draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
        meshes: &'global Vec<Mesh>,
        commands: CommandList,
        layer: LayerRef<'encoder>,
        texture_pool: &'global mut TexturePool,
    ) {
        // In other cases, the commands could use the texture that they're meant for.
        let is_direct = matches!(render_target_mode, RenderTargetMode::FreshWithColor(_));
        let (target, is_complete) = self.draw_commands_to(
            is_direct.then_some(frame_view),
            render_target_mode,
            descriptors,
            meshes,
            commands,
            staging_belt,
            chunk_buffers,
            draw_encoder,
            layer,
            texture_pool,
            (0, 0),
        );
        if is_complete {
            return;
        }

        run_copy_pipeline(
            descriptors,
            self.format,
            frame_view,
            target.color_view(),
            1,
            draw_encoder,
        );
    }

    /// `origin` is the position of the surface relative to the coordinates in the commands.
    #[expect(clippy::too_many_arguments)]
    #[instrument(level = "debug", skip_all)]
    pub fn draw_commands<'encoder, 'global: 'encoder>(
        &self,
        render_target_mode: RenderTargetMode,
        descriptors: &'encoder Descriptors,
        meshes: &'encoder Vec<Mesh>,
        commands: CommandList,
        staging_belt: &'encoder mut wgpu::util::StagingBelt,
        chunk_buffers: &'encoder mut ChunkBuffers,
        draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
        nearest_layer: LayerRef<'encoder>,
        texture_pool: &'encoder mut TexturePool,
        origin: (i32, i32),
    ) -> CommandTarget {
        let (target, _) = self.draw_commands_to(
            None,
            render_target_mode,
            descriptors,
            meshes,
            commands,
            staging_belt,
            chunk_buffers,
            draw_encoder,
            nearest_layer,
            texture_pool,
            origin,
        );
        target
    }

    /// The same as `draw_commands`, but tries to have the result in `output`, where it's needed in the
    /// end. Returns whether that has worked, in which case it isn't complete in the target.
    ///
    /// Graphics processors that render in tiles have to load and store all of a surface for each pass,
    /// so this saves a considerable part of the time for a frame.
    #[expect(clippy::too_many_arguments)]
    fn draw_commands_to<'encoder, 'global: 'encoder>(
        &self,
        output: Option<&wgpu::TextureView>,
        render_target_mode: RenderTargetMode,
        descriptors: &'encoder Descriptors,
        meshes: &'encoder Vec<Mesh>,
        commands: CommandList,
        staging_belt: &'encoder mut wgpu::util::StagingBelt,
        chunk_buffers: &'encoder mut ChunkBuffers,
        draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
        nearest_layer: LayerRef<'encoder>,
        texture_pool: &'encoder mut TexturePool,
        origin: (i32, i32),
    ) -> (CommandTarget, bool) {
        let mut is_complete = false;
        let target = CommandTarget::new(
            descriptors,
            texture_pool,
            self.size,
            self.format,
            self.sample_count,
            render_target_mode,
            draw_encoder,
        );

        let mut mask_state = MaskState::empty();
        let chunks = chunk_blends(
            commands,
            descriptors,
            staging_belt,
            chunk_buffers,
            draw_encoder,
            meshes,
            self.quality,
            &target,
            origin,
            match nearest_layer {
                LayerRef::Current => LayerRef::Parent(&target),
                layer => layer,
            },
            texture_pool,
        );

        let mut chunks = chunks.into_iter().peekable();
        while let Some(chunk) = chunks.next() {
            match chunk {
                Chunk::Draw {
                    blend_regions,
                    chunk,
                    needs_stencil,
                    chunk_buffer_builder,
                } => {
                    for region in blend_regions {
                        target.update_blend_buffer(descriptors, texture_pool, draw_encoder, region);
                    }
                    chunk_buffer_builder.copy_to(
                        staging_belt,
                        &descriptors.device,
                        draw_encoder,
                        chunk_buffers,
                    );

                    let output = output.filter(|_| chunks.peek().is_none());
                    is_complete = output.is_some();
                    // What was drawn before is only in the target, so that comes first.
                    let mut background = None;
                    let color_attachment =
                        match output {
                            Some(output) if self.sample_count > 1 => target
                                .color_attachments()
                                .map(|attachment| wgpu::RenderPassColorAttachment {
                                    resolve_target: Some(output),
                                    ..attachment
                                }),
                            Some(output) => {
                                let clear_color = target.take_clear_color();
                                if clear_color.is_none() {
                                    background =
                                        Some(copy_bind_group(descriptors, target.color_view()));
                                }
                                Some(wgpu::RenderPassColorAttachment {
                                    view: output,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(clear_color.unwrap_or_default()),
                                        store: wgpu::StoreOp::Store,
                                    },
                                    depth_slice: None,
                                })
                            }
                            None => target.color_attachments(),
                        };
                    let last_mask_state = chunk.iter().rev().find_map(|command| match command {
                        DrawCommand::SetMask(state) => Some(*state),
                        _ => None,
                    });
                    let keeps_stencil = last_mask_state.unwrap_or(mask_state).count > 0;

                    counts::add_pass();
                    let mut render_pass = draw_encoder.scoped_render_pass(
                        format!(
                            "Chunked draw calls {}",
                            if needs_stencil {
                                "(with stencil)"
                            } else {
                                "(Stencilless)"
                            }
                        ),
                        wgpu::RenderPassDescriptor {
                            color_attachments: &[color_attachment],
                            depth_stencil_attachment: if needs_stencil {
                                target.stencil_attachment(
                                    descriptors,
                                    texture_pool,
                                    mask_state.count > 0,
                                    keeps_stencil,
                                )
                            } else {
                                None
                            },
                            ..Default::default()
                        },
                    );
                    if let Some(background) = &background {
                        let pipeline = descriptors.copy_pipeline(self.format, 1, needs_stencil);
                        render_pass.set_pipeline(&pipeline);
                        render_pass.set_bind_group(2, background, &[]);
                        render_pass.draw(0..3, 0..1);
                        counts::add_draw(1);
                    }
                    render_pass.set_bind_group(0, target.globals().bind_group(), &[]);
                    render_pass.set_bind_group(1, &chunk_buffers.bind_group, &[]);
                    let mut renderer = CommandRenderer::new(
                        &self.pipelines,
                        chunk_buffers,
                        &mut mask_state,
                        needs_stencil,
                    );

                    for command in &chunk {
                        // There are so many of these that keeping track of them takes a while.
                        if cfg!(any(
                            feature = "profile-with-tracy",
                            feature = "render_debug_labels"
                        )) {
                            renderer.execute(&mut render_pass.scope(command.name()), command);
                        } else {
                            renderer.execute(&mut render_pass, command);
                        }
                    }
                }
                Chunk::Blend {
                    texture,
                    blend_mode: ChunkBlendMode::Shader(shader),
                    needs_stencil,
                    scissor: _,
                } => {
                    assert!(!needs_stencil, "Shader blend mode not implemented in masks");
                    let parent_blend_buffer = target.update_blend_buffer(
                        descriptors,
                        texture_pool,
                        draw_encoder,
                        PixelRegion::for_whole_size(target.width(), target.height()),
                    );
                    run_pixelbender_shader_impl(
                        descriptors,
                        shader,
                        ShaderMode::Filter,
                        &[
                            PixelBenderShaderArgument::ImageInput {
                                index: 0,
                                channels: 0xFF,
                                name: "background".to_string(),
                                texture: Some(ImageInputTexture::TextureRef(
                                    parent_blend_buffer.texture(),
                                )),
                            },
                            PixelBenderShaderArgument::ImageInput {
                                index: 1,
                                channels: 0xff,
                                name: "foreground".to_string(),
                                texture: Some(ImageInputTexture::TextureRef(texture.texture())),
                            },
                        ],
                        parent_blend_buffer.texture(),
                        draw_encoder,
                        target.color_attachments(),
                        target.sample_count(),
                        &FilterSource::for_entire_texture(texture.texture(), texture.view()),
                    )
                    .expect("Failed to run PixelBender blend mode");
                }
                Chunk::Blend {
                    texture,
                    blend_mode: ChunkBlendMode::Complex(blend_mode),
                    needs_stencil,
                    scissor,
                } => {
                    let parent = match blend_mode {
                        ComplexBlend::Alpha | ComplexBlend::Erase => {
                            match nearest_layer {
                                LayerRef::None => {
                                    // An Alpha or Erase with no Layer above it should be ignored
                                    continue;
                                }
                                LayerRef::Current => &target,
                                LayerRef::Parent(layer) => layer,
                            }
                        }
                        _ => &target,
                    };

                    let parent_blend_buffer = parent.update_blend_buffer(
                        descriptors,
                        texture_pool,
                        draw_encoder,
                        PixelRegion::for_whole_size(parent.width(), parent.height()),
                    );

                    let blend_bind_group =
                        descriptors
                            .device
                            .create_bind_group(&wgpu::BindGroupDescriptor {
                                label: create_debug_label!(
                                    "Complex blend binds {:?} {}",
                                    blend_mode,
                                    if needs_stencil {
                                        "(with stencil)"
                                    } else {
                                        "(Stencilless)"
                                    }
                                )
                                .as_deref(),
                                layout: &descriptors.bind_layouts.blend,
                                entries: &[
                                    wgpu::BindGroupEntry {
                                        binding: 0,
                                        resource: wgpu::BindingResource::TextureView(
                                            parent_blend_buffer.view(),
                                        ),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 1,
                                        resource: wgpu::BindingResource::TextureView(
                                            texture.view(),
                                        ),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 2,
                                        resource: wgpu::BindingResource::Sampler(
                                            descriptors.bitmap_samplers.get_sampler(false, false),
                                        ),
                                    },
                                ],
                            });

                    counts::add_pass();
                    let mut render_pass =
                        draw_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: create_debug_label!(
                                "Complex blend {:?} {}",
                                blend_mode,
                                if needs_stencil {
                                    "(with stencil)"
                                } else {
                                    "(Stencilless)"
                                }
                            )
                            .as_deref(),
                            color_attachments: &[target.color_attachments()],
                            depth_stencil_attachment: if needs_stencil {
                                target.stencil_attachment(descriptors, texture_pool, true, true)
                            } else {
                                None
                            },
                            ..Default::default()
                        });
                    render_pass.set_bind_group(0, target.globals().bind_group(), &[]);

                    if needs_stencil {
                        if let Some(reference) = mask_state.stencil_reference() {
                            render_pass.set_stencil_reference(reference);
                        }
                        render_pass.set_pipeline(
                            self.pipelines.complex_blends[blend_mode].pipeline_for(mask_state.mode),
                        );
                    } else {
                        render_pass.set_pipeline(
                            self.pipelines.complex_blends[blend_mode].stencilless_pipeline(),
                        );
                    }

                    if let Some(scissor) = scissor {
                        set_scissor(&mut render_pass, &scissor);
                    }

                    render_pass.set_bind_group(2, &blend_bind_group, &[]);

                    render_pass.set_vertex_buffer(
                        0,
                        descriptors
                            .quad
                            .vertex_buffer
                            .slice(descriptors.quad.vertices_pos.clone()),
                    );
                    render_pass.set_index_buffer(
                        descriptors.quad.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );

                    render_pass.draw_indexed(descriptors.quad.indices_quad.clone(), 0, 0..1);
                    counts::add_draw(1);

                    // See `Stages::reset_scissor`.
                    if scissor.is_some() {
                        set_scissor(
                            &mut render_pass,
                            &PixelRegion::for_whole_size(target.width(), target.height()),
                        );
                    }
                }
            }
        }

        // If nothing happened, ensure it's cleared so we don't operate on garbage data
        target.ensure_cleared(draw_encoder);

        (target, is_complete)
    }

    pub fn quality(&self) -> StageQuality {
        self.quality
    }

    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    pub fn size(&self) -> wgpu::Extent3d {
        self.size
    }
}
