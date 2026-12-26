//! Shows the background of a movie beside the stage, in the room that `Stage::set_side_width` reserves.
//!
//! This is for screens with round corners, or with a hole for the camera. The movie doesn't know about
//! that room. All kinds of things can be there that it has moved off the stage, while others end right
//! at the edge. So this decides what's shown there:
//!
//! - The background, along with everything else within the same container. Where the background ends, it
//!   goes on as its own mirror image.
//! - Plain rectangles that reach from one edge of the stage to the other, such as what darkens
//!   everything behind a dialog. They get wider.
//! - Nothing else. It's cut off at the edges of the stage, just like without this room.
//!
//! The background is the first thing on the display list that covers all of the stage by itself.

use crate::context::RenderContext;
use crate::display_object::{BoundsMode, DisplayObject, TDisplayObject};
use crate::drawing::Drawing;
use ruffle_render::bitmap::PixelRegion;
use ruffle_render::commands::{Command, CommandHandler};
use ruffle_render::matrix::Matrix;
use ruffle_render::transform::Transform;
use swf::{Color, FillStyle, Rectangle, ShapeRecord, Twips};

/// How far from the edges of the stage something can end, and still count as covering it. Movies are
/// often a few pixels off, for example because they round its size. In pixels of the stage.
const TOLERANCE: f64 = 8.0;

/// How much of the background's end the mirror image can hide, in pixels of the stage. Pictures often
/// look a bit different right there.
const INSET: f64 = 16.0;

/// How much of a mirror image lies over what it goes on from. There could be a gap otherwise, because
/// places are only as precise as this.
const OVERLAP: Twips = Twips::new(2);

/// What is known about the sides while the stage is rendered.
#[derive(Clone, Copy, Debug)]
pub struct Sides {
    /// The whole picture, and the stage within it. Both are in the coordinates of the picture.
    picture: Rectangle<Twips>,
    stage: Rectangle<Twips>,
    tolerance: Twips,
    inset: Twips,

    /// Whether the background was found.
    has_background: bool,

    /// Whether nothing is cut off at the moment, because it belongs to the background.
    is_uncut: bool,

    /// Where the background ends.
    ends: Option<Ends>,
}

#[derive(Clone, Copy, Debug)]
struct Ends {
    left: Twips,
    right: Twips,

    /// How the background has moved, see `Motion::to_previous`.
    to_previous: Matrix,

    /// The index of the command that comes after all of its layers.
    next_command: usize,
}

/// Something that reaches from one edge of the stage to the other.
struct Cover {
    bounds: Rectangle<Twips>,
    kind: CoverKind,
}

#[derive(PartialEq)]
enum CoverKind {
    /// It looks the same everywhere.
    Plain,
    Picture,
}

/// For a container that has the background among its children.
pub struct Scene {
    outer_bounds: Option<Rectangle<Twips>>,

    /// The index of its first command, and the movement at that point.
    start: usize,
    to_previous: Matrix,
}

impl Sides {
    /// `stage` is in the coordinates of the picture, and `scale` how large its pixels are.
    pub fn new(picture: Rectangle<Twips>, stage: Rectangle<Twips>, scale: f32) -> Self {
        Self {
            picture,
            stage,
            tolerance: Twips::from_pixels(TOLERANCE * f64::from(scale)),
            inset: Twips::from_pixels(INSET * f64::from(scale)),
            has_background: false,
            is_uncut: false,
            ends: None,
        }
    }

    /// Returns nothing if it doesn't reach that far.
    fn cover(
        &self,
        matrix: Matrix,
        bounds: Rectangle<Twips>,
        is_plain: impl FnOnce() -> bool,
    ) -> Option<Cover> {
        if matrix.b != 0.0 || matrix.c != 0.0 {
            return None;
        }
        let bounds = matrix * bounds;
        if bounds.x_min > self.stage.x_min + self.tolerance
            || bounds.x_max < self.stage.x_max - self.tolerance
        {
            None
        } else if is_plain() {
            let kind = CoverKind::Plain;
            Some(Cover { bounds, kind })
        } else {
            let kind = CoverKind::Picture;
            self.is_covered_by(&bounds)
                .then_some(Cover { bounds, kind })
        }
    }

    fn cover_by_object(&self, context: &RenderContext, object: DisplayObject<'_>) -> Option<Cover> {
        let matrix = context.transform_stack.transform().matrix * object.base().matrix();
        if object.is_bitmap_cached() {
            // This can be anything. It takes longer to find out its size, and it's only of interest if it
            // could be one of the background's layers, such as fog.
            self.ends?;
            let view = context.stage.view_matrix();
            let bounds = object.render_bounds_with_transform(&matrix, true, &view);
            return self.cover(Matrix::IDENTITY, bounds, || false);
        }
        match object {
            DisplayObject::Bitmap(bitmap) => {
                let data = bitmap.bitmap_data();
                // Movies can make their background from smaller pictures.
                let picture = data.picture_region();
                let region =
                    picture.unwrap_or(PixelRegion::for_whole_size(data.width(), data.height()));
                let bounds = Rectangle {
                    x_min: Twips::from_pixels(region.x_min.into()),
                    x_max: Twips::from_pixels(region.x_max.into()),
                    y_min: Twips::from_pixels(region.y_min.into()),
                    y_max: Twips::from_pixels(region.y_max.into()),
                };
                self.cover(matrix, bounds, || picture.is_none())
            }
            DisplayObject::Graphic(graphic) => {
                let bounds = graphic.self_bounds(BoundsMode::Engine);
                self.cover(matrix, bounds, || graphic.is_plain_rectangle())
            }
            _ => None,
        }
    }

    /// Whether something with these bounds covers the stage from top to bottom.
    fn is_covered_by(&self, bounds: &Rectangle<Twips>) -> bool {
        bounds.y_min <= self.stage.y_min + self.tolerance
            && bounds.y_max >= self.stage.y_max - self.tolerance
    }

    /// Things are only cut off at the sides.
    fn stage_with_footer(&self) -> Rectangle<Twips> {
        Rectangle {
            x_min: self.stage.x_min,
            x_max: self.stage.x_max,
            ..self.picture
        }
    }

    /// Maps something with these bounds to one that reaches both edges of the picture.
    fn widen(&self, bounds: &Rectangle<Twips>) -> Matrix {
        // A bit further than that, because places are rounded
        let left = bounds.x_min.min(self.picture.x_min - Twips::ONE_PX);
        let right = bounds.x_max.max(self.picture.x_max + Twips::ONE_PX);
        let scale = (right - left).to_pixels() / bounds.width().to_pixels();
        Matrix {
            a: scale as f32,
            tx: left - Twips::from_pixels(bounds.x_min.to_pixels() * scale),
            ..Matrix::IDENTITY
        }
    }
}

/// Whether this is a rectangle with a single color.
pub fn is_plain_rectangle(shape: &swf::Shape) -> bool {
    let mut edges = 0;
    matches!(shape.styles.fill_styles[..], [FillStyle::Color(_)])
        && shape.styles.line_styles.is_empty()
        && shape.shape.iter().all(|record| match record {
            ShapeRecord::StyleChange(change) => change.new_styles.is_none(),
            ShapeRecord::StraightEdge { delta } => {
                edges += 1;
                edges <= 4 && (delta.dx == Twips::ZERO || delta.dy == Twips::ZERO)
            }
            ShapeRecord::CurvedEdge { .. } => false,
        })
}

fn to_previous(context: &RenderContext<'_, '_>) -> Matrix {
    context
        .motion
        .map_or(Matrix::IDENTITY, |motion| motion.to_previous())
}

/// Has to be called before the stage is rendered.
pub fn begin<'gc>(context: &mut RenderContext<'_, 'gc>, sides: Sides) {
    context.sides = Some(sides);
    cut(context);
}

/// Has to be called after the stage was rendered.
pub fn end(context: &mut RenderContext<'_, '_>) {
    if let Some(sides) = context.sides {
        end_cut(context, sides);
        context.sides = None;
    }
}

/// Cuts off everything that follows at the edges of the stage.
fn cut(context: &mut RenderContext<'_, '_>) {
    if let Some(sides) = context.sides {
        context.commands.push_mask();
        draw_mask(context, sides);
        context.commands.activate_mask();
        context.visible_bounds = Some(sides.stage_with_footer());
    }
}

fn end_cut(context: &mut RenderContext<'_, '_>, sides: Sides) {
    context.commands.deactivate_mask();
    draw_mask(context, sides);
    context.commands.pop_mask();
    context.visible_bounds = Some(sides.picture);
}

fn draw_mask(context: &mut RenderContext<'_, '_>, sides: Sides) {
    let motion = context.motion;
    context.set_motion(motion.map(|motion| motion.unmoved()));
    // The color doesn't matter, as this is a mask.
    context.commands.draw_rect(
        Color::BLACK,
        Matrix::create_box_from_rectangle(&sides.stage_with_footer()),
    );
    context.set_motion(motion);
}

/// The number of masks for what follows. If there are any besides the one from `cut`, they are in the
/// way of showing something at the sides.
fn mask_depth(context: &RenderContext<'_, '_>) -> i32 {
    let commands = context.commands.commands.iter();
    commands.fold(0, |depth, command| match command {
        Command::PushMask => depth + 1,
        Command::PopMask => depth - 1,
        _ => depth,
    })
}

/// Has to be used for the children of a container in place of `render`. `scene` has to be `None` at
/// first, and to be passed on to `end_scene` after all of them.
pub fn render_child<'gc>(
    child: DisplayObject<'gc>,
    context: &mut RenderContext<'_, 'gc>,
    scene: &mut Option<Scene>,
) {
    let sides = context.sides.as_ref();
    let cover = sides.and_then(|sides| sides.cover_by_object(context, child));
    match cover {
        Some(cover) => {
            if let Some(sides) = context.sides
                && !sides.has_background
                && sides.is_covered_by(&cover.bounds)
                && is_background(child)
                && mask_depth(context) == 1
            {
                *scene = Some(begin_scene(context, sides));
            }
            render_cover(context, cover, |context| child.render(context));
        }
        None => child.render(context),
    }
}

/// A plain rectangle is more likely to be in front of something. Movies often make the bitmap for their
/// background before they have loaded its picture, though.
fn is_background(object: DisplayObject<'_>) -> bool {
    match object {
        DisplayObject::Graphic(graphic) => !graphic.is_plain_rectangle(),
        _ => true,
    }
}

/// The same for what a container draws itself.
pub fn render_drawing(drawing: &Drawing, context: &mut RenderContext<'_, '_>) {
    let cover = context.sides.as_ref().and_then(|sides| {
        let matrix = context.transform_stack.transform().matrix;
        sides.cover(matrix, drawing.self_bounds(true), || {
            drawing.is_plain_rectangle()
        })
    });
    match cover {
        Some(cover) => render_cover(context, cover, |context| drawing.render(context)),
        None => drawing.render(context),
    }
}

fn begin_scene(context: &mut RenderContext<'_, '_>, sides: Sides) -> Scene {
    let outer_bounds = context.visible_bounds;
    end_cut(context, sides);
    context.sides = Some(Sides {
        has_background: true,
        is_uncut: true,
        ..sides
    });
    Scene {
        outer_bounds,
        start: context.commands.commands.len(),
        to_previous: to_previous(context),
    }
}

/// See `render_child`.
pub fn end_scene(context: &mut RenderContext<'_, '_>, scene: Option<Scene>) {
    if let Some(scene) = scene
        && let Some(sides) = context.sides
    {
        if let Some(ends) = sides.ends {
            // It never hides anything on the stage.
            let ends = Ends {
                left: (ends.left + sides.inset)
                    .min(sides.stage.x_min)
                    .max(ends.left),
                right: (ends.right - sides.inset)
                    .max(sides.stage.x_max)
                    .min(ends.right),
                ..ends
            };
            extend(context, sides, ends, scene.start, scene.to_previous);
        }
        context.sides = Some(Sides {
            is_uncut: false,
            ..sides
        });
        cut(context);
        context.visible_bounds = scene.outer_bounds;
    }
}

fn render_cover<'a, 'gc>(
    context: &mut RenderContext<'a, 'gc>,
    cover: Cover,
    render: impl FnOnce(&mut RenderContext<'a, 'gc>),
) {
    let Some(sides) = context.sides else {
        return render(context);
    };
    let ends = |context: &RenderContext<'_, '_>| Ends {
        left: cover.bounds.x_min,
        right: cover.bounds.x_max,
        to_previous: to_previous(context),
        next_command: context.commands.commands.len(),
    };
    if sides.is_uncut {
        render(context);
        if cover.kind == CoverKind::Picture && mask_depth(context) == 0 {
            // It ends where its first layer does
            let last = ends(context);
            let first = sides.ends.unwrap_or(last);
            context.sides = Some(Sides {
                ends: Some(Ends {
                    next_command: last.next_command,
                    ..first
                }),
                ..sides
            });
        }
        return;
    }
    if mask_depth(context) != 1 {
        return render(context);
    }

    let outer_bounds = context.visible_bounds;
    end_cut(context, sides);
    match cover.kind {
        CoverKind::Plain => {
            let parent = context.transform_stack.transform().matrix;
            let matrix = parent
                .inverse()
                .map(|inverse| inverse * sides.widen(&cover.bounds) * parent);
            context.transform_stack.push(&Transform {
                matrix: matrix.unwrap_or_default(),
                ..Default::default()
            });
            render(context);
            context.transform_stack.pop();
        }
        CoverKind::Picture => {
            let start = context.commands.commands.len();
            render(context);
            extend(context, sides, ends(context), start, to_previous(context));
        }
    }
    cut(context);
    context.visible_bounds = outer_bounds;
}

/// Has the background go on as its mirror image, where its ends can be seen. It begins with the given
/// command. `to_previous` is the movement at that point.
fn extend(
    context: &mut RenderContext<'_, '_>,
    sides: Sides,
    ends: Ends,
    start: usize,
    to_previous: Matrix,
) {
    /// Pictures between two frames can show things that are a bit off their place.
    const MARGIN: Twips = Twips::from_pixels_i32(60);

    let mut images = vec![];
    let mut add_image = |end: Twips, room: std::ops::Range<Twips>| {
        let mask = Command::DrawRect {
            // The color doesn't matter, as this is a mask.
            color: Color::BLACK,
            matrix: Matrix::create_box_from_rectangle(&Rectangle {
                x_min: room.start,
                x_max: room.end,
                ..sides.picture
            }),
        };
        let motion_of_mask = Command::Motion(ends.to_previous);
        images.extend([motion_of_mask.clone(), Command::PushMask, mask.clone()]);
        images.push(Command::ActivateMask);
        let commands = &context.commands.commands[start..ends.next_command];
        Mirror::new(end, ends.to_previous).add_image(commands, to_previous, room, &mut images);
        images.extend([motion_of_mask, Command::DeactivateMask, mask]);
        images.push(Command::PopMask);
    };
    if ends.left > sides.picture.x_min {
        add_image(ends.left, sides.picture.x_min - MARGIN..ends.left + OVERLAP);
    }
    if ends.right < sides.picture.x_max {
        add_image(
            ends.right,
            ends.right - OVERLAP..sides.picture.x_max + MARGIN,
        );
    }
    if images.is_empty() {
        return;
    }
    match context.motion {
        Some(_) => images.push(Command::Motion(ends.to_previous)),
        None => images.retain(|command| !matches!(command, Command::Motion(_))),
    }
    // The background can have a part without a picture, which must not hide this. Everything else
    // comes after it.
    let next = ends.next_command;
    context.commands.commands.splice(next..next, images);
}

struct Mirror {
    matrix: Matrix,

    /// Where the mirror was in the previous frame, as it moves along with the background.
    previous: Matrix,
}

impl Mirror {
    fn new(x: Twips, to_previous: Matrix) -> Self {
        let matrix = Matrix {
            a: -1.0,
            tx: x + x,
            ..Matrix::IDENTITY
        };
        let previous = to_previous
            .inverse()
            .map_or(matrix, |inverse| to_previous * matrix * inverse);
        Self { matrix, previous }
    }

    /// Only includes what could be seen in the given room.
    fn add_image(
        &self,
        commands: &[Command],
        to_previous: Matrix,
        room: std::ops::Range<Twips>,
        images: &mut Vec<Command>,
    ) {
        images.push(Command::Motion(self.motion(&to_previous)));
        for command in commands {
            if let Command::RenderBitmap {
                transform, region, ..
            } = command
            {
                let bounds = self.matrix
                    * transform.matrix
                    * Rectangle {
                        x_min: Twips::ZERO,
                        x_max: Twips::from_pixels(region.width().into()),
                        y_min: Twips::ZERO,
                        y_max: Twips::from_pixels(region.height().into()),
                    };
                if bounds.x_min > room.end || bounds.x_max < room.start {
                    continue;
                }
            }
            let mut command = command.clone();
            self.apply(&mut command);
            images.push(command);
        }
    }

    fn apply(&self, command: &mut Command) {
        match command {
            Command::Motion(to_previous) => *to_previous = self.motion(to_previous),
            Command::RenderBitmap { transform, .. }
            | Command::RenderStage3D { transform, .. }
            | Command::RenderShape { transform, .. } => {
                transform.matrix = self.matrix * transform.matrix;
            }
            Command::DrawRect { matrix, .. }
            | Command::DrawLine { matrix, .. }
            | Command::DrawLineRect { matrix, .. } => *matrix = self.matrix * *matrix,
            Command::Blend(commands, _) => {
                commands.commands.iter_mut().for_each(|c| self.apply(c));
            }
            Command::RenderAlphaMask {
                maskee_commands,
                mask_commands,
            } => {
                let commands = maskee_commands.commands.iter_mut();
                commands
                    .chain(&mut mask_commands.commands)
                    .for_each(|c| self.apply(c));
            }
            Command::PushMask
            | Command::ActivateMask
            | Command::DeactivateMask
            | Command::PopMask => {}
        }
    }

    /// How the image of something moves that moves like this.
    fn motion(&self, to_previous: &Matrix) -> Matrix {
        // The matrix is its own inverse
        self.previous * *to_previous * self.matrix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, y: f64) -> Matrix {
        Matrix::translate(Twips::from_pixels(x), Twips::from_pixels(y))
    }

    #[test]
    fn images_move_along_with_the_background() {
        let scrolling = at(12.0, -5.0);
        let mirror = Mirror::new(Twips::from_pixels(100.0), scrolling);
        assert_eq!(mirror.motion(&scrolling), scrolling);

        // This stays at its place on the screen, which comes closer to the mirror from one side
        assert_eq!(mirror.motion(&Matrix::IDENTITY), at(24.0, 0.0));
    }

    #[test]
    fn images_move_the_other_way() {
        let mirror = Mirror::new(Twips::from_pixels(100.0), Matrix::IDENTITY);
        assert_eq!(mirror.motion(&at(7.0, 3.0)), at(-7.0, 3.0));
        assert_eq!(mirror.matrix * at(130.0, 0.0), {
            Matrix {
                a: -1.0,
                ..at(70.0, 0.0)
            }
        });
    }

    #[test]
    fn plain_rectangles_reach_the_edges() {
        let rectangle = |x_min: f64, x_max: f64| Rectangle {
            x_min: Twips::from_pixels(x_min),
            x_max: Twips::from_pixels(x_max),
            y_min: Twips::ZERO,
            y_max: Twips::from_pixels(100.0),
        };
        let sides = Sides::new(rectangle(0.0, 2340.0), rectangle(140.0, 2200.0), 1.5);
        for (x_min, x_max) in [(139.7, 2200.4), (140.0, 2200.0), (-50.0, 2210.0)] {
            let bounds = rectangle(x_min, x_max);
            let widened = sides.widen(&bounds) * bounds;
            assert!(widened.x_min <= sides.picture.x_min);
            assert!(widened.x_max >= sides.picture.x_max);
        }
    }
}
