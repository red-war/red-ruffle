//! Does what the renderer would do with small bitmaps.
//!
//! It takes the renderer a pass of its own each time that something is drawn into a bitmap, and the
//! pixels have to be uploaded before that, and copied back once someone reads them. If there are only
//! a few of them, all of this takes much longer than the drawing itself. The results only differ from
//! those of the renderer by how they are rounded.

use crate::bitmap::bitmap_data::{BitmapData, BitmapRawData, Color};
use gc_arena::Mutation;
use ruffle_render::backend::RenderBackend;
use ruffle_render::bitmap::PixelRegion;
use ruffle_render::matrix::Matrix;
use ruffle_render::quality::StageQuality;
use swf::ColorMatrixFilter;

/// How many pixels are few enough.
const MAX_PIXELS: u32 = 128 * 128;

fn is_small(region: PixelRegion) -> bool {
    region.width() * region.height() <= MAX_PIXELS
}

fn whole_region(bitmap: BitmapData<'_>) -> PixelRegion {
    PixelRegion::for_whole_size(bitmap.width(), bitmap.height())
}

/// The locations within a pixel that decide about how much of it is covered. All graphics APIs have
/// the same ones, but not all graphics processors can take two or more than four of them.
fn sample_locations(quality: StageQuality) -> &'static [(f32, f32)] {
    match quality.sample_count() {
        1 => &[(0.5, 0.5)],
        _ => &[
            (0.375, 0.125),
            (0.875, 0.375),
            (0.125, 0.625),
            (0.625, 0.875),
        ],
    }
}

/// Maps coordinates of the bitmap that's drawn into to those of the one that's drawn.
struct ToSource {
    matrix: Matrix,
    tx: f32,
    ty: f32,
    determinant: f32,
    width: f32,
    height: f32,
}

impl ToSource {
    fn new(matrix: Matrix, source: BitmapData<'_>) -> Option<Self> {
        let determinant = matrix.a * matrix.d - matrix.b * matrix.c;
        (determinant.is_finite() && determinant.abs() > 1.0e-6).then(|| Self {
            matrix,
            tx: matrix.tx.to_pixels() as f32,
            ty: matrix.ty.to_pixels() as f32,
            determinant,
            width: source.width() as f32,
            height: source.height() as f32,
        })
    }

    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        let Matrix { a, b, c, d, .. } = self.matrix;
        let (x, y) = (x - self.tx, y - self.ty);
        (
            (d * x - c * y) / self.determinant,
            (a * y - b * x) / self.determinant,
        )
    }

    fn is_inside(&self, x: f32, y: f32) -> bool {
        let (x, y) = self.map(x, y);
        (0.0..self.width).contains(&x) && (0.0..self.height).contains(&y)
    }
}

fn channels(color: Color) -> [f32; 4] {
    [color.red(), color.green(), color.blue(), color.alpha()].map(f32::from)
}

fn from_channels(channels: [f32; 4]) -> Color {
    // This rounds to the nearest value, and keeps it from getting out of range
    let [r, g, b, a] = channels.map(|channel| (channel + 0.5) as u8);
    Color::rgba(r, g, b, a)
}

/// Returns the color at the given place, which may be somewhat outside of the bitmap.
fn sample(bitmap: &BitmapRawData<'_>, x: f32, y: f32) -> [f32; 4] {
    let pixel = |x: f32, y: f32| {
        let x = x.clamp(0.0, (bitmap.width() - 1) as f32);
        let y = y.clamp(0.0, (bitmap.height() - 1) as f32);
        channels(bitmap.get_pixel32_raw(x as u32, y as u32))
    };
    // The color of a pixel is at its center
    let (x, y) = (x - 0.5, y - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let mix = |a: [f32; 4], b: [f32; 4], share: f32| {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * share)
    };
    mix(
        mix(pixel(left, top), pixel(left + 1.0, top), x - left),
        mix(
            pixel(left, top + 1.0),
            pixel(left + 1.0, top + 1.0),
            x - left,
        ),
        y - top,
    )
}

/// Draws a bitmap with smoothing into the given region of another one, which it doesn't go beyond.
/// Returns whether that was possible. If it wasn't, nothing has happened, and it's up to the renderer.
///
/// Without smoothing, the results would depend on how exactly the renderer calculates.
#[expect(clippy::too_many_arguments)]
pub fn draw_on_cpu<'gc>(
    mc: &Mutation<'gc>,
    renderer: &mut dyn RenderBackend,
    source: BitmapData<'gc>,
    target: BitmapData<'gc>,
    region: PixelRegion,
    matrix: Matrix,
    quality: StageQuality,
) -> bool {
    if !is_small(region)
        || source.ptr_eq(target)
        || source.disposed()
        || !source.can_read(whole_region(source))
        || !target.can_read(whole_region(target))
    {
        return false;
    }
    let Some(to_source) = ToSource::new(matrix, source) else {
        return false;
    };
    let locations = sample_locations(quality);

    let source = source.read_area(whole_region(source), renderer);
    let mut target = target.sync(renderer).borrow_mut(mc);

    for y in region.y_min..region.y_max {
        for x in region.x_min..region.x_max {
            let (left, top) = (x as f32, y as f32);
            let covered = locations
                .iter()
                .filter(|(x, y)| to_source.is_inside(left + x, top + y))
                .count();
            if covered == 0 {
                continue;
            }

            let (source_x, source_y) = to_source.map(left + 0.5, top + 0.5);
            let color = sample(&source, source_x, source_y);
            let old = channels(target.get_pixel32_raw(x, y));
            let coverage = covered as f32 / locations.len() as f32;
            let blended =
                std::array::from_fn(|i| old[i] + coverage * (color[i] - old[i] * color[3] / 255.0));
            target.set_pixel32_raw(x, y, from_channels(blended));
        }
    }

    target.set_cpu_dirty(mc, region);
    true
}

/// Applies the filter to a part of a bitmap, and puts the result into another one, or the same.
/// Returns whether that was possible, like `draw_on_cpu`.
#[expect(clippy::too_many_arguments)]
pub fn apply_color_matrix_on_cpu<'gc>(
    mc: &Mutation<'gc>,
    renderer: &mut dyn RenderBackend,
    source: BitmapData<'gc>,
    source_point: (u32, u32),
    source_size: (u32, u32),
    target: BitmapData<'gc>,
    target_point: (i32, i32),
    filter: &ColorMatrixFilter,
) -> bool {
    let source_region =
        PixelRegion::for_region(source_point.0, source_point.1, source_size.0, source_size.1);
    if !is_small(source_region)
        || source_region.x_max > source.width()
        || source_region.y_max > source.height()
        || !target.transparency()
        || !source.can_read(source_region)
        || !target.can_read(whole_region(target))
    {
        return false;
    }

    let mut available_region = source_region;
    let mut target_region = whole_region(target);
    target_region.clamp_with_intersection(
        target_point,
        (source_point.0 as i32, source_point.1 as i32),
        (source_size.0 as i32, source_size.1 as i32),
        &mut available_region,
    );
    if target_region.width() == 0 || target_region.height() == 0 {
        return true;
    }

    let apply = |color: Color| {
        let [r, g, b, a] = channels(color);
        // A fully transparent pixel has no color
        let factor = if a > 0.0 { 255.0 / a } else { 0.0 };
        let color = [r * factor, g * factor, b * factor, a, 1.0];
        let mut rows = filter.matrix.chunks_exact(5).map(|row| {
            let sum: f32 = row.iter().zip(color).map(|(m, channel)| m * channel).sum();
            sum.clamp(0.0, 255.0)
        });
        let mut next = || rows.next().unwrap_or_default();
        let (r, g, b, a) = (next(), next(), next(), next());
        from_channels([r * a / 255.0, g * a / 255.0, b * a / 255.0, a])
    };

    let result: Vec<Color> = {
        let source = source.read_area(source_region, renderer);
        (0..target_region.height())
            .flat_map(|y| (0..target_region.width()).map(move |x| (x, y)))
            .map(|(x, y)| {
                apply(
                    source.get_pixel32_raw(available_region.x_min + x, available_region.y_min + y),
                )
            })
            .collect()
    };

    let mut target = target.sync(renderer).borrow_mut(mc);
    for (row, y) in result
        .chunks_exact(target_region.width() as usize)
        .zip(target_region.y_min..)
    {
        for (color, x) in row.iter().zip(target_region.x_min..) {
            target.set_pixel32_raw(x, y, *color);
        }
    }
    target.set_cpu_dirty(mc, target_region);
    true
}
