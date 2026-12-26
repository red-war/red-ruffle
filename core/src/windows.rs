//! Keeps windows within content, such as dialogs, in view when there isn't room for all of a movie.

use crate::context::UpdateContext;
use crate::display_object::{
    BoundsMode, DisplayObject, DisplayObjectPtr, Stage, TDisplayObject, TDisplayObjectContainer,
    TInteractiveObject,
};
use crate::events::MouseButton;
use ruffle_render::matrix::Matrix;
use swf::{Rectangle, Twips};

/// For how many frames new objects are watched closely, as windows can move and grow at first.
const OPENING_FRAMES: u32 = 20;

/// How many frames it can take until a change to a window that was already open is noticed.
const CHECK_INTERVAL: u32 = 10;

/// What content has moved by itself this many checks in a row is left alone, as it would only jump
/// back and forth otherwise.
const MAX_MOVES: u32 = 3;

/// How far windows can be out of view without anything being done about it.
const TOLERANCE: Twips = Twips::from_pixels_i32(5);

/// Moves windows to the middle of the viewport if they would be partly out of view otherwise, and
/// makes them smaller if they don't fit into it. To content, it looks like it had done so itself.
///
/// This assumes that content has its objects in a number of layers, and shows windows directly
/// within one of them, above something else. They have to fit into the area that the movie was made
/// for.
#[derive(Default)]
pub struct WindowFitter {
    /// What there is in the layers, along with the number of frames since it appeared.
    objects: Vec<(*const DisplayObjectPtr, u32)>,
    windows: Vec<FittedWindow>,
    frames: u32,
    was_mouse_down: bool,
}

/// How a window was left the last time.
struct FittedWindow {
    object: *const DisplayObjectPtr,
    matrix: Matrix,
    bounds: Rectangle<Twips>,
    view: Rectangle<Twips>,

    /// How large this has made it, compared to the size that it has from content.
    scale: f32,

    /// How many checks in a row have found it moved by content.
    moves: u32,
}

impl WindowFitter {
    /// Has to be called ahead of each frame that is drawn.
    pub fn update(&mut self, context: &mut UpdateContext<'_>) {
        let movie = movie_area(context.stage);
        let view = context.stage.view_bounds();
        if intersection(&view, &movie) == movie && self.windows.iter().all(|w| w.scale == 1.0) {
            self.objects.clear();
            return;
        }

        // Windows can be dragged, and are left alone while and where the user does so.
        let is_mouse_down = context.input.is_mouse_down(MouseButton::Left);
        let was_mouse_down = std::mem::replace(&mut self.was_mouse_down, is_mouse_down);
        if is_mouse_down {
            return;
        }

        self.frames += 1;
        let is_check_due = was_mouse_down || self.frames.is_multiple_of(CHECK_INTERVAL);
        let previous = std::mem::take(&mut self.objects);
        let mut found_window = false;
        let objects: Vec<_> = objects_in_layers(context.stage.into()).collect();
        let ground = ground(&objects, &movie);
        for object in objects {
            let age = previous
                .iter()
                .find(|(other, _)| *other == object.as_ptr())
                .map_or(0, |(_, age)| age.saturating_add(1));
            self.objects.push((object.as_ptr(), age));

            // Objects can have thousands of others within them, so this doesn't look at all of them
            // each time. What is below a window has been in view before that opened.
            let is_due = age < OPENING_FRAMES || (is_check_due && !found_window);
            let is_ground = ground.is_some_and(|ground| ground.as_ptr() == object.as_ptr());
            if !is_due || is_ground || !reacts_to_mouse(object) {
                continue;
            }
            let mut appearance = Appearance::default();
            appearance.add(object, &movie);
            if appearance.is_window(&movie) {
                found_window = true;
                let is_opening = age < OPENING_FRAMES;
                self.fit(object, appearance.bounds, view, was_mouse_down, is_opening);
            }
        }
    }

    fn fit(
        &mut self,
        object: DisplayObject<'_>,
        bounds: Rectangle<Twips>,
        view: Rectangle<Twips>,
        was_mouse_down: bool,
        is_opening: bool,
    ) {
        let matrix = object.base().matrix();
        let mut window = FittedWindow {
            object: object.as_ptr(),
            matrix,
            bounds,
            view,
            scale: 1.0,
            moves: 0,
        };
        if let Some(index) = self.windows.iter().position(|w| w.object == window.object) {
            let last = self.windows.swap_remove(index);
            // Otherwise, content has set the size anew.
            let has_same_size = (last.matrix.a, last.matrix.d) == (matrix.a, matrix.d);
            if has_same_size {
                window.scale = last.scale;
            }
            if last.view == view && !is_opening {
                if last.moves == MAX_MOVES {
                    window.moves = MAX_MOVES;
                } else if last.matrix != matrix && !was_mouse_down {
                    window.moves = last.moves + 1;
                }
            }
            let is_unchanged = last.matrix == matrix && last.bounds == bounds;
            let was_dragged = was_mouse_down && has_same_size;
            if last.view == view && (is_unchanged || was_dragged) || window.moves == MAX_MOVES {
                self.windows.push(window);
                return;
            }
        }

        let scale_to_fit = |room: Twips, length: Twips| {
            (room.to_pixels() / length.to_pixels()) as f32 * window.scale
        };
        let scale = scale_to_fit(view.width(), bounds.width())
            .min(scale_to_fit(view.height(), bounds.height()))
            .min(1.0);
        let change = scale / window.scale;

        let place = |min: Twips, max: Twips, view_min: Twips, view_max: Twips| {
            let center = (min + max) / 2;
            let extent = Twips::from_pixels((max - min).to_pixels() * f64::from(change) / 2.0);
            let is_in_view =
                center - extent >= view_min - TOLERANCE && center + extent <= view_max + TOLERANCE;
            let new_center = if is_in_view {
                center
            } else {
                (view_min + view_max) / 2
            };
            (center, new_center)
        };
        let (x, new_x) = place(bounds.x_min, bounds.x_max, view.x_min, view.x_max);
        let (y, new_y) = place(bounds.y_min, bounds.y_max, view.y_min, view.y_max);

        let parent = object
            .parent()
            .map_or(Matrix::IDENTITY, |parent| parent.local_to_global_matrix());
        if (new_x, new_y, change) != (x, y, 1.0)
            && let Some(to_parent) = parent.inverse()
        {
            let movement = Matrix::translate(new_x, new_y)
                * Matrix::scale(change, change)
                * Matrix::translate(-x, -y);
            window.matrix = to_parent * movement * parent * matrix;
            window.bounds = movement * bounds;
            window.scale = scale;
            object.set_matrix(window.matrix);
            object.set_transformed_by_script(true);
            object.invalidate_cached_bitmap();
        }
        self.windows.push(window);
    }
}

/// The visible containers that are directly within one of the layers, with the topmost first.
fn objects_in_layers(stage: DisplayObject<'_>) -> impl Iterator<Item = DisplayObject<'_>> {
    // The layers can be inside of several containers that have nothing else in them.
    let mut layers = visible_containers(stage);
    while let [content] = layers[..] {
        layers = visible_containers(content);
    }
    layers
        .into_iter()
        .rev()
        .flat_map(|layer| visible_containers(layer).into_iter().rev())
}

/// What is at the bottom, provided that there is something else. Once a map has been scrolled to its
/// edge, it can look like a window in that it doesn't cover all of the movie.
fn ground<'gc>(
    objects: &[DisplayObject<'gc>],
    movie: &Rectangle<Twips>,
) -> Option<DisplayObject<'gc>> {
    let mut objects = objects.iter().rev().filter(|o| is_visible(**o, movie));
    let lowest = objects.next()?;
    objects.next().map(|_| *lowest)
}

/// Finds what everything else is in front of, such as a map. It's directly within the lowest layer.
pub fn find_ground(stage: Stage<'_>) -> Option<DisplayObject<'_>> {
    let objects: Vec<_> = objects_in_layers(stage.into()).collect();
    ground(&objects, &movie_area(stage))
}

/// The area that the movie was made for.
fn movie_area(stage: Stage<'_>) -> Rectangle<Twips> {
    let (width, height) = stage.movie_size();
    Rectangle {
        x_min: Twips::ZERO,
        x_max: Twips::from_pixels(width.into()),
        y_min: Twips::ZERO,
        y_max: Twips::from_pixels(height.into()),
    }
}

/// Whether there is something to see of an object, or of its children.
fn is_visible(object: DisplayObject<'_>, area: &Rectangle<Twips>) -> bool {
    object.visible()
        && object.alpha() != 0.0
        && (visible_part(object, area).is_valid()
            || object.as_container().is_some_and(|container| {
                container
                    .iter_render_list()
                    .any(|child| is_visible(child, area))
            }))
}

/// Which part of an object itself is within the given area.
fn visible_part(object: DisplayObject<'_>, area: &Rectangle<Twips>) -> Rectangle<Twips> {
    let bounds = object.local_to_global_matrix() * object.self_bounds(BoundsMode::Engine);
    intersection(&bounds, area)
}

fn visible_containers(parent: DisplayObject<'_>) -> Vec<DisplayObject<'_>> {
    parent.as_container().map_or_else(Vec::new, |parent| {
        parent
            .iter_render_list()
            .filter(|child| child.visible() && child.as_container().is_some())
            .collect()
    })
}

/// This is what tells windows from tooltips.
fn reacts_to_mouse(object: DisplayObject<'_>) -> bool {
    object.as_interactive().is_some_and(|o| o.mouse_enabled())
        || object
            .as_container()
            .is_some_and(|o| o.raw_container().mouse_children())
}

/// What there is to see of an object, including its children.
#[derive(Default)]
struct Appearance {
    /// Unlike `world_bounds`, this leaves out what is hidden or cut off.
    bounds: Rectangle<Twips>,

    /// The size of the largest single part, in square pixels.
    largest_part: f64,

    parts: usize,
}

impl Appearance {
    /// Adds what there is to see of an object within the given area.
    fn add(&mut self, object: DisplayObject<'_>, area: &Rectangle<Twips>) {
        if !object.visible() || object.alpha() == 0.0 || object.maskee().is_some() {
            return;
        }
        let mut area = *area;
        if let Some(mask) = object.masker() {
            area = intersection(&area, &mask.world_bounds(BoundsMode::Engine));
        }
        if object.has_scroll_rect() {
            area = intersection(&area, &object.world_bounds(BoundsMode::Engine));
        }

        let part = visible_part(object, &area);
        if part.is_valid() {
            self.bounds = self.bounds.union(&part);
            self.largest_part = self.largest_part.max(size(&part));
            self.parts += 1;
        }

        if let Some(container) = object.as_container() {
            for child in container.iter_render_list() {
                self.add(child, &area);
            }
        }
    }

    /// Windows are near the middle of the movie, and neither small nor as large as all of it. They
    /// have some content on a background, unlike the controls that are spread around the edges.
    fn is_window(&self, movie: &Rectangle<Twips>) -> bool {
        let is_central = |min: Twips, max: Twips, full: Twips| {
            let center = (min + max) / 2;
            max - min >= full / 4 && center >= full / 4 && center <= full * 3 / 4
        };
        self.parts > 3
            && self.bounds != *movie
            && self.largest_part >= size(&self.bounds) / 2.0
            && is_central(self.bounds.x_min, self.bounds.x_max, movie.x_max)
            && is_central(self.bounds.y_min, self.bounds.y_max, movie.y_max)
    }
}

fn size(area: &Rectangle<Twips>) -> f64 {
    area.width().to_pixels() * area.height().to_pixels()
}

fn intersection(a: &Rectangle<Twips>, b: &Rectangle<Twips>) -> Rectangle<Twips> {
    if !a.is_valid() || !b.is_valid() || !a.intersects(b) {
        return Rectangle::INVALID;
    }
    Rectangle {
        x_min: a.x_min.max(b.x_min),
        x_max: a.x_max.min(b.x_max),
        y_min: a.y_min.max(b.y_min),
        y_max: a.y_max.min(b.y_max),
    }
}
