use crate::backend::ShapeHandle;
use crate::bitmap::{BitmapHandle, PixelRegion, PixelSnapping};
use crate::matrix::Matrix;
use crate::pixel_bender::PixelBenderShaderHandle;
use crate::transform::Transform;
use swf::{BlendMode, Color, Twips};

pub trait CommandHandler {
    fn render_bitmap(
        &mut self,
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    );
    fn render_stage3d(&mut self, bitmap: BitmapHandle, transform: Transform);
    fn render_shape(&mut self, shape: ShapeHandle, transform: Transform);
    fn render_alpha_mask(&mut self, maskee_commands: CommandList, mask_commands: CommandList);
    fn draw_rect(&mut self, color: Color, matrix: Matrix);
    fn draw_line(&mut self, color: Color, matrix: Matrix);
    fn draw_line_rect(&mut self, color: Color, matrix: Matrix);
    fn push_mask(&mut self);
    fn activate_mask(&mut self);
    fn deactivate_mask(&mut self);
    fn pop_mask(&mut self);

    fn blend(&mut self, commands: CommandList, blend_mode: RenderBlendMode);

    /// Tells how everything that follows has moved, by means of a matrix that maps its place to the
    /// one that it had in the previous frame. See `CommandList::in_between`.
    fn motion(&mut self, _to_previous: Matrix) {}
}

/// Holds either a normal BlendMode, or the shader for BlendMode.SHADER.
///
/// We cannot store the `PixelBenderShaderHandle` directly in `ExtendedBlendMode`,
/// since we need to remember the shader even if the blend mode is changed
/// to something else (so that the shader will still be used if we switch back)
#[derive(Debug, Clone, PartialEq)]
pub enum RenderBlendMode {
    Builtin(BlendMode),
    Shader(PixelBenderShaderHandle),
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct CommandList {
    pub commands: Vec<Command>,

    /// The number of mask regions in the process of being drawn.
    /// This is used to discard drawing commands of nested maskers, which Flash does not support.
    maskers_in_progress: u32,
}

impl CommandList {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether there is nothing to draw.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.commands
            .iter()
            .all(|command| matches!(command, Command::Motion(_)))
    }

    /// Whether anything has moved since the previous frame.
    pub fn has_motion(&self) -> bool {
        self.commands.iter().any(|command| match command {
            Command::Motion(_) => true,
            Command::Blend(commands, _) => commands.has_motion(),
            Command::RenderAlphaMask {
                maskee_commands,
                mask_commands,
            } => maskee_commands.has_motion() || mask_commands.has_motion(),
            _ => false,
        })
    }

    /// The commands for showing everything on its way from the previous frame (at a progress of 0) to
    /// this one (at 1).
    pub fn in_between(&self, progress: f32) -> Self {
        self.in_between_from(progress, Matrix::IDENTITY)
    }

    fn in_between_from(&self, progress: f32, to_previous: Matrix) -> Self {
        // How to get from the final place to the one that is shown.
        let offset_of = |to_previous: Matrix| {
            let rest = 1.0 - progress;
            let twips = |value: Twips| Twips::new((value.get() as f32 * rest).round() as i32);
            Matrix {
                a: 1.0 + (to_previous.a - 1.0) * rest,
                b: to_previous.b * rest,
                c: to_previous.c * rest,
                d: 1.0 + (to_previous.d - 1.0) * rest,
                tx: twips(to_previous.tx),
                ty: twips(to_previous.ty),
            }
        };
        let mut to_previous = to_previous;
        let mut offset = offset_of(to_previous);
        let mut commands = Vec::with_capacity(self.commands.len());
        for command in &self.commands {
            let moved = |transform: &Transform| Transform {
                matrix: offset * transform.matrix,
                ..transform.clone()
            };
            commands.push(match command {
                Command::Motion(new) => {
                    to_previous = *new;
                    offset = offset_of(to_previous);
                    continue;
                }
                // Build nested lists from the originals. Cloning a whole subtree first would
                // copy each bitmap and shape handle again for every layer around it.
                Command::Blend(inner, mode) => {
                    Command::Blend(inner.in_between_from(progress, to_previous), mode.clone())
                }
                Command::RenderAlphaMask {
                    maskee_commands,
                    mask_commands,
                } => Command::RenderAlphaMask {
                    maskee_commands: maskee_commands.in_between_from(progress, to_previous),
                    mask_commands: mask_commands.in_between_from(progress, to_previous),
                },
                Command::RenderBitmap {
                    bitmap,
                    transform,
                    smoothing,
                    pixel_snapping,
                    region,
                } => Command::RenderBitmap {
                    bitmap: bitmap.clone(),
                    transform: moved(transform),
                    smoothing: *smoothing,
                    pixel_snapping: *pixel_snapping,
                    region: *region,
                },
                Command::RenderStage3D { bitmap, transform } => Command::RenderStage3D {
                    bitmap: bitmap.clone(),
                    transform: moved(transform),
                },
                Command::RenderShape { shape, transform } => Command::RenderShape {
                    shape: shape.clone(),
                    transform: moved(transform),
                },
                Command::DrawRect { color, matrix } => Command::DrawRect {
                    color: *color,
                    matrix: offset * *matrix,
                },
                Command::DrawLine { color, matrix } => Command::DrawLine {
                    color: *color,
                    matrix: offset * *matrix,
                },
                Command::DrawLineRect { color, matrix } => Command::DrawLineRect {
                    color: *color,
                    matrix: offset * *matrix,
                },
                Command::PushMask
                | Command::ActivateMask
                | Command::DeactivateMask
                | Command::PopMask => command.clone(),
            });
        }
        Self {
            commands,
            maskers_in_progress: self.maskers_in_progress,
        }
    }

    pub fn execute(self, handler: &mut impl CommandHandler) {
        for command in self.commands {
            match command {
                Command::RenderBitmap {
                    bitmap,
                    transform,
                    smoothing,
                    pixel_snapping,
                    region,
                } => handler.render_bitmap(bitmap, transform, smoothing, pixel_snapping, region),
                Command::RenderShape { shape, transform } => handler.render_shape(shape, transform),
                Command::RenderStage3D { bitmap, transform } => {
                    handler.render_stage3d(bitmap, transform)
                }
                Command::DrawRect { color, matrix } => handler.draw_rect(color, matrix),
                Command::DrawLine { color, matrix } => handler.draw_line(color, matrix),
                Command::DrawLineRect { color, matrix } => handler.draw_line_rect(color, matrix),
                Command::PushMask => handler.push_mask(),
                Command::ActivateMask => handler.activate_mask(),
                Command::DeactivateMask => handler.deactivate_mask(),
                Command::PopMask => handler.pop_mask(),
                Command::Blend(commands, blend_mode) => handler.blend(commands, blend_mode),
                Command::Motion(to_previous) => handler.motion(to_previous),
                Command::RenderAlphaMask {
                    maskee_commands,
                    mask_commands,
                } => handler.render_alpha_mask(maskee_commands, mask_commands),
            }
        }
    }

    pub fn drawing_mask(&self) -> bool {
        self.maskers_in_progress > 0
    }
}

impl CommandHandler for CommandList {
    #[inline]
    fn render_bitmap(
        &mut self,
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    ) {
        if self.maskers_in_progress <= 1 {
            self.commands.push(Command::RenderBitmap {
                bitmap,
                transform,
                smoothing,
                pixel_snapping,
                region,
            });
        }
    }

    #[inline]
    fn render_stage3d(&mut self, bitmap: BitmapHandle, transform: Transform) {
        if self.maskers_in_progress <= 1 {
            self.commands
                .push(Command::RenderStage3D { bitmap, transform });
        }
    }

    #[inline]
    fn render_shape(&mut self, shape: ShapeHandle, transform: Transform) {
        if self.maskers_in_progress <= 1 {
            self.commands
                .push(Command::RenderShape { shape, transform });
        }
    }

    fn render_alpha_mask(&mut self, maskee_commands: CommandList, mask_commands: CommandList) {
        if self.maskers_in_progress <= 1 {
            self.commands.push(Command::RenderAlphaMask {
                maskee_commands,
                mask_commands,
            });
        }
    }

    #[inline]
    fn draw_rect(&mut self, color: Color, matrix: Matrix) {
        if self.maskers_in_progress <= 1 {
            self.commands.push(Command::DrawRect { color, matrix });
        }
    }

    #[inline]
    fn draw_line(&mut self, color: Color, matrix: Matrix) {
        if self.maskers_in_progress <= 1 {
            self.commands.push(Command::DrawLine { color, matrix });
        }
    }

    #[inline]
    fn draw_line_rect(&mut self, color: Color, matrix: Matrix) {
        if self.maskers_in_progress <= 1 {
            self.commands.push(Command::DrawLineRect { color, matrix });
        }
    }

    #[inline]
    fn push_mask(&mut self) {
        if self.maskers_in_progress == 0 {
            self.commands.push(Command::PushMask);
        }
        self.maskers_in_progress += 1;
    }

    #[inline]
    fn activate_mask(&mut self) {
        self.maskers_in_progress -= 1;
        if self.maskers_in_progress == 0 {
            self.commands.push(Command::ActivateMask);
        }
    }

    #[inline]
    fn deactivate_mask(&mut self) {
        if self.maskers_in_progress == 0 {
            self.commands.push(Command::DeactivateMask);
        }
        self.maskers_in_progress += 1;
    }

    #[inline]
    fn pop_mask(&mut self) {
        self.maskers_in_progress -= 1;
        if self.maskers_in_progress == 0 {
            self.commands.push(Command::PopMask);
        }
    }

    #[inline]
    fn blend(&mut self, commands: CommandList, blend_mode: RenderBlendMode) {
        if self.maskers_in_progress <= 1 {
            self.commands.push(Command::Blend(commands, blend_mode));
        }
    }

    fn motion(&mut self, to_previous: Matrix) {
        if let Some(Command::Motion(last)) = self.commands.last_mut() {
            // Nothing was drawn with that one.
            *last = to_previous;
        } else {
            self.commands.push(Command::Motion(to_previous));
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    RenderBitmap {
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    },
    RenderStage3D {
        bitmap: BitmapHandle,
        transform: Transform,
    },
    RenderShape {
        shape: ShapeHandle,
        transform: Transform,
    },
    RenderAlphaMask {
        maskee_commands: CommandList,
        mask_commands: CommandList,
    },
    DrawRect {
        color: Color,
        matrix: Matrix,
    },
    DrawLine {
        color: Color,
        matrix: Matrix,
    },
    DrawLineRect {
        color: Color,
        matrix: Matrix,
    },
    PushMask,
    ActivateMask,
    DeactivateMask,
    PopMask,
    Blend(CommandList, RenderBlendMode),

    /// See `CommandHandler::motion`.
    Motion(Matrix),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_motion_is_local_to_each_list() {
        let shift = |x| Matrix::translate(Twips::new(x), Twips::ZERO);
        let mut contents = CommandList::new();
        contents.draw_rect(Color::WHITE, shift(6));
        contents.motion(shift(-8));
        contents.draw_line(Color::RED, shift(10));
        let mut mask = CommandList::new();
        mask.draw_line_rect(Color::BLACK, shift(4));
        let mut layer = CommandList::new();
        layer.render_alpha_mask(contents, mask);
        let mut scene = CommandList::new();
        scene.motion(shift(20));
        let mode = RenderBlendMode::Builtin(BlendMode::Multiply);
        scene.blend(layer, mode.clone());
        scene.draw_rect(Color::RED, shift(8));

        let original = scene.clone();
        for (progress, parent, inner) in [(0.0, 20, -8), (0.5, 10, -4), (1.0, 0, 0)] {
            let mut contents = CommandList::new();
            contents.draw_rect(Color::WHITE, shift(6 + parent));
            contents.draw_line(Color::RED, shift(10 + inner));
            let mut mask = CommandList::new();
            mask.draw_line_rect(Color::BLACK, shift(4 + parent));
            let mut layer = CommandList::new();
            layer.render_alpha_mask(contents, mask);
            let mut expected = CommandList::new();
            expected.blend(layer, mode.clone());
            expected.draw_rect(Color::RED, shift(8 + parent));
            assert_eq!(scene.in_between(progress), expected);
        }
        assert_eq!(scene, original);
    }
}
