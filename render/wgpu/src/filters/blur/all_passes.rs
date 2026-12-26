//! Does all passes of a blur filter at once, with a compute shader.
//!
//! A filter with the highest quality has 15 passes in each direction. That's not much work for the
//! graphics processor, but it takes long to prepare 30 render passes.

use super::Kernel;
use crate::backend::RenderTargetMode;
use crate::buffer_pool::TexturePool;
use crate::descriptors::Descriptors;
use crate::filters::FilterSource;
use crate::surface::target::CommandTarget;
use crate::utils::{BufferDimensions, capture_image};
use bytemuck::{Pod, Zeroable};
use std::sync::Mutex;
use wgpu::util::{DeviceExt, StagingBelt};

/// The size of a workgroup in `blur_all_passes.wgsl`.
const LINES_PER_GROUP: u32 = 32;

/// Larger pictures are rare, and would need a lot of memory.
const MAX_PIXELS: u32 = 1 << 21;

const MIN_BUFFER_SIZE: u64 = 1 << 18;

/// This is a 1:1 match of `struct Direction` in `blur_all_passes.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable, PartialEq)]
struct DirectionUniform {
    full_size: f32,
    outer_weight: f32,
    m: u32,
    passes: u32,
}

impl DirectionUniform {
    /// Without a kernel, there's nothing to do in this direction.
    fn new(kernel: Option<Kernel>, passes: u32) -> Self {
        kernel.map_or(Self::zeroed(), |kernel| Self {
            full_size: kernel.full_size,
            outer_weight: kernel.alpha,
            m: kernel.m as u32,
            passes,
        })
    }
}

/// This is a 1:1 match of `struct Filter` in `blur_all_passes.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable, PartialEq)]
struct AllPassesUniform {
    size: [u32; 2],
    stride: u32,
    first_picture: u32,
    horizontal: DirectionUniform,
    vertical: DirectionUniform,
}

pub struct AllPasses {
    bind_group_layout: wgpu::BindGroupLayout,
    rows_pipeline: wgpu::ComputePipeline,
    columns_pipeline: wgpu::ComputePipeline,
    uniform_buffer: wgpu::Buffer,

    /// Has the pictures between the passes. All filters use the same buffer, one after the other.
    pixels: Mutex<Option<wgpu::Buffer>>,
}

impl AllPasses {
    /// Returns `None` if the graphics processor can't do this, or doesn't do it right.
    pub fn new(descriptors: &Descriptors) -> Option<Self> {
        let limits = &descriptors.limits;
        if cfg!(target_family = "wasm")
            || limits.max_compute_workgroup_size_x < LINES_PER_GROUP
            || limits.max_compute_invocations_per_workgroup < LINES_PER_GROUP
            || limits.max_compute_workgroups_per_dimension
                < limits.max_texture_dimension_2d.div_ceil(LINES_PER_GROUP)
            || limits.max_storage_buffers_per_shader_stage < 1
            || limits.max_storage_buffer_binding_size < Self::buffer_size(MAX_PIXELS)
        {
            return None;
        }

        let device = &descriptors.device;
        let label = create_debug_label!("Shader filter/blur_all_passes.wgsl");
        let shader = wgpu::ShaderModuleDescriptor {
            label: label.as_deref(),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../../shaders/filter/blur_all_passes.wgsl").into(),
            ),
        };
        // SAFETY: Every loop of the shader ends after as many steps as there are pixels in a line, or
        // passes.
        let shader = unsafe {
            device.create_shader_module_trusted(
                shader,
                wgpu::ShaderRuntimeChecks {
                    force_loop_bounding: false,
                    ..Default::default()
                },
            )
        };

        let uniform_size = std::mem::size_of::<AllPassesUniform>() as u64;
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: create_debug_label!("Blur filter binds (all passes)").as_deref(),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(uniform_size),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let make_pipeline = |entry_point| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: create_debug_label!("Blur filter ({entry_point})").as_deref(),
                layout: Some(&layout),
                module: &shader,
                entry_point: Some(entry_point),
                compilation_options: wgpu::PipelineCompilationOptions {
                    zero_initialize_workgroup_memory: false,
                    ..Default::default()
                },
                cache: crate::pipeline_cache::current().as_ref(),
            })
        };

        let all_passes = Self {
            rows_pipeline: make_pipeline("blur_rows"),
            columns_pipeline: make_pipeline("blur_columns"),
            uniform_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: uniform_size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            bind_group_layout,
            pixels: Mutex::new(None),
        };
        if !all_passes.is_right(descriptors) {
            tracing::warn!("Blurring with a compute shader doesn't work on this device");
            return None;
        }
        Some(all_passes)
    }

    /// Whether a picture isn't too large for this.
    pub fn fits((width, height): (u32, u32)) -> bool {
        Self::stride(width)
            .checked_mul(height)
            .is_some_and(|pixels| pixels <= MAX_PIXELS)
    }

    /// The source has to be an entire texture, and has to fit.
    #[expect(clippy::too_many_arguments)]
    pub fn apply(
        &self,
        descriptors: &Descriptors,
        texture_pool: &mut TexturePool,
        draw_encoder: &mut wgpu::CommandEncoder,
        staging_belt: &mut StagingBelt,
        source: &FilterSource,
        horizontal: Option<Kernel>,
        vertical: Option<Kernel>,
        passes: u32,
    ) -> CommandTarget {
        let pixels = self.blur(
            descriptors,
            draw_encoder,
            staging_belt,
            source,
            horizontal,
            vertical,
            passes,
        );
        let target = CommandTarget::new(
            descriptors,
            texture_pool,
            source.texture.size(),
            source.texture.format(),
            1,
            RenderTargetMode::FreshWithColor(wgpu::Color::TRANSPARENT),
            draw_encoder,
        );
        draw_encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(Self::stride(source.size.0) * 4),
                    rows_per_image: None,
                },
            },
            target.color_texture().as_image_copy(),
            source.texture.size(),
        );
        // It has been written to, so it must not be cleared any more.
        target.take_clear_color();
        target
    }

    /// Returns the buffer that has the result at its beginning.
    #[expect(clippy::too_many_arguments)]
    fn blur(
        &self,
        descriptors: &Descriptors,
        encoder: &mut wgpu::CommandEncoder,
        staging_belt: &mut StagingBelt,
        source: &FilterSource,
        horizontal: Option<Kernel>,
        vertical: Option<Kernel>,
        passes: u32,
    ) -> wgpu::Buffer {
        let (width, height) = source.size;
        let stride = Self::stride(width);
        let pixels = self.take_buffer(&descriptors.device, Self::buffer_size(stride * height));

        let horizontal = DirectionUniform::new(horizontal, passes);
        let vertical = DirectionUniform::new(vertical, passes);
        let uniform = AllPassesUniform {
            size: [width, height],
            stride,
            first_picture: (horizontal.passes + vertical.passes) % 2,
            horizontal,
            vertical,
        };
        let uniform = [uniform];
        let uniform: &[u8] = bytemuck::cast_slice(&uniform);
        staging_belt
            .write_buffer(
                encoder,
                &self.uniform_buffer,
                0,
                wgpu::BufferSize::new(uniform.len() as u64).expect("Definitely not zero."),
            )
            .copy_from_slice(uniform);

        let bind_group = descriptors
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: create_debug_label!("Blur filter group (all passes)").as_deref(),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: pixels.as_entire_binding(),
                    },
                ],
            });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: create_debug_label!("Blur filter (all passes)").as_deref(),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_pipeline(&self.rows_pipeline);
        pass.dispatch_workgroups(height.div_ceil(LINES_PER_GROUP), 1, 1);
        pass.set_pipeline(&self.columns_pipeline);
        pass.dispatch_workgroups(width.div_ceil(LINES_PER_GROUP), 1, 1);
        drop(pass);

        pixels
    }

    fn take_buffer(&self, device: &wgpu::Device, size: u64) -> wgpu::Buffer {
        let mut pixels = self
            .pixels
            .lock()
            .expect("Should not be able to lock recursively");
        if let Some(pixels) = &*pixels
            && pixels.size() >= size
        {
            return pixels.clone();
        }
        pixels
            .insert(device.create_buffer(&wgpu::BufferDescriptor {
                label: create_debug_label!("Blur filter pixels").as_deref(),
                size: size.next_power_of_two().max(MIN_BUFFER_SIZE),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }))
            .clone()
    }

    /// The number of pixels between two rows, so that the result can be copied to a texture.
    fn stride(width: u32) -> u32 {
        width.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT / 4)
    }

    /// There are two pictures with 4 bytes for each pixel.
    fn buffer_size(pixels: u32) -> u64 {
        pixels as u64 * 2 * 4
    }

    /// Blurs a small picture, and compares it with what it should look like. Few programs use compute
    /// shaders on phones, so their drivers can't be relied on.
    fn is_right(&self, descriptors: &Descriptors) -> bool {
        const WIDTH: usize = 75;
        const HEIGHT: usize = 41;
        const PASSES: u32 = 3;
        const TOLERANCE: u8 = 2;

        // Some noise next to something with sharp edges
        let picture: Vec<[u8; 4]> = (0..WIDTH * HEIGHT)
            .map(|i| {
                let (x, y) = (i % WIDTH, i / WIDTH);
                if x < 30 {
                    let noise = (i as u32).wrapping_mul(0x9E37_79B1) ^ 0x5555;
                    noise.wrapping_mul(noise | 1).to_le_bytes()
                } else if (40..60).contains(&x) && (10..30).contains(&y) {
                    [255, 128, 3, 255]
                } else {
                    [0; 4]
                }
            })
            .collect();
        let (Some(horizontal), Some(vertical)) = (Kernel::new(7.3), Kernel::new(4.0)) else {
            return false;
        };

        let size = wgpu::Extent3d {
            width: WIDTH as u32,
            height: HEIGHT as u32,
            depth_or_array_layers: 1,
        };
        let device = &descriptors.device;
        let texture = device.create_texture_with_data(
            &descriptors.queue,
            &wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            Default::default(),
            bytemuck::cast_slice(&picture),
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut staging_belt = StagingBelt::new(device.clone(), 1024);
        let pixels = self.blur(
            descriptors,
            &mut encoder,
            &mut staging_belt,
            &FilterSource::for_entire_texture(&texture, &texture.create_view(&Default::default())),
            Some(horizontal),
            Some(vertical),
            PASSES,
        );
        let dimensions = BufferDimensions::new(WIDTH, HEIGHT, wgpu::TextureFormat::Rgba8Unorm);
        let result = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: dimensions.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&pixels, 0, &result, 0, dimensions.size());
        staging_belt.finish();
        let index = descriptors.queue.submit([encoder.finish()]);

        let mut expected = picture;
        blur_lines(&mut expected, WIDTH, 1, WIDTH, HEIGHT, horizontal, PASSES);
        blur_lines(&mut expected, 1, WIDTH, HEIGHT, WIDTH, vertical, PASSES);
        capture_image(device, &result, &dimensions, Some(index), |rgba, stride| {
            rgba.chunks(stride as usize)
                .zip(expected.chunks(WIDTH))
                .all(|(row, expected)| {
                    row.iter()
                        .zip(expected.as_flattened())
                        .all(|(a, b)| a.abs_diff(*b) <= TOLERANCE)
                })
        })
    }
}

/// Does the same as the shader, for one direction.
fn blur_lines(
    pixels: &mut [[u8; 4]],
    line_step: usize,
    step: usize,
    length: usize,
    lines: usize,
    kernel: Kernel,
    passes: u32,
) {
    let m = kernel.m as usize;
    for line in 0..lines {
        for _ in 0..passes {
            let source: Vec<[u8; 4]> = (0..length)
                .map(|x| pixels[line * line_step + x * step])
                .collect();
            for x in 0..length {
                let blurred = std::array::from_fn(|channel| {
                    let at = |x: usize| source[x.min(length - 1)][channel] as u32;
                    let inner: u32 = (0..=2 * m).map(|i| at((x + i).saturating_sub(m))).sum();
                    let outer = at(x.saturating_sub(m + 1)) + at(x + m + 1);
                    let total = inner as f64 + outer as f64 * kernel.alpha as f64;
                    (total / kernel.full_size as f64 + 0.0005) as u8
                });
                pixels[line * line_step + x * step] = blurred;
            }
        }
    }
}
