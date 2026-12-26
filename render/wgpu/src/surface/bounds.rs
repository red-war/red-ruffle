//! Works out which part of a surface commands draw to, so that the rest can be left alone.

use crate::as_texture;
use crate::mesh::as_mesh;
use ruffle_render::bitmap::PixelRegion;
use ruffle_render::commands::{Command, CommandList, RenderBlendMode};
use ruffle_render::matrix::Matrix;
use ruffle_render::transform::Transform;
use swf::BlendMode;

/// An area in pixels. It may exceed the surface, and be larger than what is actually drawn to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x_min: f32,
    pub y_min: f32,
    pub x_max: f32,
    pub y_max: f32,
}

impl Bounds {
    pub const EMPTY: Self = Self {
        x_min: f32::INFINITY,
        y_min: f32::INFINITY,
        x_max: f32::NEG_INFINITY,
        y_max: f32::NEG_INFINITY,
    };

    pub const EVERYTHING: Self = Self {
        x_min: f32::NEG_INFINITY,
        y_min: f32::NEG_INFINITY,
        x_max: f32::INFINITY,
        y_max: f32::INFINITY,
    };

    pub const UNIT: Self = Self::of_size(1.0, 1.0);

    /// Room for antialiasing, pixel snapping and lines, which are at least a pixel wide.
    const MARGIN: f32 = 2.0;

    pub const fn of_size(width: f32, height: f32) -> Self {
        Self {
            x_min: 0.0,
            y_min: 0.0,
            x_max: width,
            y_max: height,
        }
    }

    pub fn is_empty(&self) -> bool {
        // This is also the case if any of them isn't a number.
        !(self.x_min < self.x_max && self.y_min < self.y_max)
    }

    pub fn include(&mut self, x: f32, y: f32) {
        self.x_min = self.x_min.min(x);
        self.y_min = self.y_min.min(y);
        self.x_max = self.x_max.max(x);
        self.y_max = self.y_max.max(y);
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            x_min: self.x_min.min(other.x_min),
            y_min: self.y_min.min(other.y_min),
            x_max: self.x_max.max(other.x_max),
            y_max: self.y_max.max(other.y_max),
        }
    }

    pub fn intersection(self, other: Self) -> Self {
        Self {
            x_min: self.x_min.max(other.x_min),
            y_min: self.y_min.max(other.y_min),
            x_max: self.x_max.min(other.x_max),
            y_max: self.y_max.min(other.y_max),
        }
    }

    /// The pixels whose center is within the bounds, which are those that a rectangle covers.
    pub fn covered_pixels(self, surface: PixelRegion) -> PixelRegion {
        // Casts saturate, so negative positions turn into 0.
        let pixel = |position: f32| (position - 0.5).ceil() as u32;
        let (x_min, y_min) = (
            pixel(self.x_min).max(surface.x_min).min(surface.x_max),
            pixel(self.y_min).max(surface.y_min).min(surface.y_max),
        );
        PixelRegion {
            x_min,
            y_min,
            x_max: pixel(self.x_max).min(surface.x_max).max(x_min),
            y_max: pixel(self.y_max).min(surface.y_max).max(y_min),
        }
    }

    /// Where something with these bounds ends up on the surface.
    pub fn transformed(self, transform: &Transform) -> Self {
        // These don't only depend on the matrix.
        if transform.tz != 0.0 || transform.perspective_projection.is_some() {
            return Self::EVERYTHING;
        }
        self.multiplied(&transform.matrix)
    }

    pub fn multiplied(self, matrix: &Matrix) -> Self {
        let result = self.multiplied_exactly(matrix);
        Self {
            x_min: result.x_min - Self::MARGIN,
            y_min: result.y_min - Self::MARGIN,
            x_max: result.x_max + Self::MARGIN,
            y_max: result.y_max + Self::MARGIN,
        }
    }

    /// The same as `multiplied`, but without any margin.
    pub fn multiplied_exactly(self, matrix: &Matrix) -> Self {
        let mut result = Self::EMPTY;
        if self.x_min > self.x_max || self.y_min > self.y_max {
            return result;
        }
        let (tx, ty) = (matrix.tx.to_pixels() as f32, matrix.ty.to_pixels() as f32);
        for (x, y) in [
            (self.x_min, self.y_min),
            (self.x_max, self.y_min),
            (self.x_min, self.y_max),
            (self.x_max, self.y_max),
        ] {
            result.include(
                matrix.a * x + matrix.c * y + tx,
                matrix.b * x + matrix.d * y + ty,
            );
        }
        result
    }
}

/// Keeps track of the masks around the commands, given that nothing is visible outside of them.
#[derive(Debug, Default)]
pub struct MaskBounds {
    /// For each active mask, the bounds of what can be seen through it and those around it.
    active: Vec<Bounds>,

    /// The bounds of the masks that are being drawn.
    pending: Vec<Bounds>,

    /// How many masks are being cleared.
    clearing: u32,
}

impl MaskBounds {
    /// The area that commands can draw to at the moment.
    pub fn visible(&self) -> Bounds {
        self.active.last().copied().unwrap_or(Bounds::EVERYTHING)
    }

    /// Call this for everything that is drawn. Returns whether it is content rather than a mask.
    pub fn draw(&mut self, bounds: Bounds) -> bool {
        if let Some(mask) = self.pending.last_mut() {
            *mask = mask.union(bounds);
            false
        } else {
            self.clearing == 0
        }
    }

    pub fn push(&mut self) {
        self.pending.push(Bounds::EMPTY);
    }

    pub fn activate(&mut self) {
        let mask = self.pending.pop().unwrap_or(Bounds::EVERYTHING);
        self.active.push(mask.intersection(self.visible()));
    }

    pub fn deactivate(&mut self) {
        self.active.pop();
        self.clearing += 1;
    }

    pub fn pop(&mut self) {
        self.clearing = self.clearing.saturating_sub(1);
    }
}

/// The part of the surface that the commands draw to.
pub fn bounds_of(commands: &CommandList) -> Bounds {
    let mut result = Bounds::EMPTY;
    let mut masks = MaskBounds::default();
    for command in &commands.commands {
        let bounds = match command {
            Command::RenderBitmap {
                transform,
                pixel_snapping,
                region,
                ..
            } => {
                let mut transform = transform.clone();
                pixel_snapping.apply(&mut transform.matrix);
                Bounds::of_size(region.width() as f32, region.height() as f32)
                    .transformed(&transform)
            }
            Command::RenderStage3D { bitmap, transform } => {
                let texture = &as_texture(bitmap).texture;
                Bounds::of_size(texture.width() as f32, texture.height() as f32)
                    .transformed(transform)
            }
            Command::RenderShape { shape, transform } => {
                as_mesh(shape).bounds.transformed(transform)
            }
            Command::RenderAlphaMask {
                maskee_commands,
                mask_commands,
            } => bounds_of(maskee_commands).intersection(bounds_of(mask_commands)),
            Command::DrawRect { matrix, .. }
            | Command::DrawLine { matrix, .. }
            | Command::DrawLineRect { matrix, .. } => Bounds::UNIT.multiplied(matrix),
            Command::Blend(commands, mode) => {
                if needs_whole_surface(mode) {
                    Bounds::EVERYTHING
                } else {
                    bounds_of(commands)
                }
            }
            Command::PushMask => {
                masks.push();
                continue;
            }
            Command::ActivateMask => {
                masks.activate();
                continue;
            }
            Command::DeactivateMask => {
                masks.deactivate();
                continue;
            }
            Command::PopMask => {
                masks.pop();
                continue;
            }
            Command::Motion(_) => continue,
        };
        let visible = bounds.intersection(masks.visible());
        if !visible.is_empty() && masks.draw(visible) {
            result = result.union(visible);
        }
    }
    result
}

/// Whether a blend mode needs the surfaces it involves to have the same size and position.
pub fn needs_whole_surface(mode: &RenderBlendMode) -> bool {
    matches!(
        mode,
        RenderBlendMode::Shader(_) | RenderBlendMode::Builtin(BlendMode::Alpha | BlendMode::Erase)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use swf::Twips;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Command {
        Command::DrawRect {
            color: swf::Color::WHITE,
            matrix: Matrix::create_box(
                width,
                height,
                Twips::from_pixels(x.into()),
                Twips::from_pixels(y.into()),
            ),
        }
    }

    fn list(commands: Vec<Command>) -> CommandList {
        let mut list = CommandList::new();
        list.commands = commands;
        list
    }

    fn bounds(x_min: f32, y_min: f32, x_max: f32, y_max: f32) -> Bounds {
        Bounds {
            x_min: x_min - Bounds::MARGIN,
            y_min: y_min - Bounds::MARGIN,
            x_max: x_max + Bounds::MARGIN,
            y_max: y_max + Bounds::MARGIN,
        }
    }

    #[test]
    fn covers_pixels_by_their_center() {
        let surface = PixelRegion::for_whole_size(100, 100);
        let region = Bounds {
            x_min: -3.0,
            y_min: 1.5,
            x_max: 2.4,
            y_max: 3.6,
        }
        .covered_pixels(surface);
        assert_eq!(region, PixelRegion::for_region(0, 1, 2, 3));

        let outside = Bounds {
            x_min: 200.0,
            y_min: 0.0,
            x_max: 300.0,
            y_max: 10.0,
        }
        .covered_pixels(surface);
        assert_eq!((outside.width(), outside.height()), (0, 10));
    }

    #[test]
    fn covers_all_draws() {
        let commands = list(vec![
            rect(10.0, 20.0, 30.0, 40.0),
            Command::Blend(
                list(vec![rect(-5.0, 30.0, 10.0, 10.0)]),
                RenderBlendMode::Builtin(BlendMode::Multiply),
            ),
        ]);
        assert_eq!(bounds_of(&commands), bounds(-5.0, 20.0, 40.0, 60.0));
        assert!(bounds_of(&CommandList::new()).is_empty());
    }

    #[test]
    fn stays_within_masks() {
        let commands = list(vec![
            Command::PushMask,
            rect(10.0, 10.0, 10.0, 10.0),
            Command::ActivateMask,
            rect(0.0, 0.0, 100.0, 15.0),
            Command::DeactivateMask,
            rect(10.0, 10.0, 10.0, 10.0),
            Command::PopMask,
        ]);
        assert_eq!(bounds_of(&commands), bounds(10.0, 10.0, 20.0, 15.0));
    }

    #[test]
    fn covers_everything_for_alpha() {
        let commands = list(vec![Command::Blend(
            list(vec![rect(0.0, 0.0, 1.0, 1.0)]),
            RenderBlendMode::Builtin(BlendMode::Alpha),
        )]);
        assert_eq!(bounds_of(&commands), Bounds::EVERYTHING);
    }
}
