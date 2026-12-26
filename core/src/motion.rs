//! Finds out how things have moved since the previous frame of the movie.
//!
//! Most screens show more pictures per second than a movie has frames. With this, the renderer can
//! let everything glide to its next place instead of having it jump there. The movie itself doesn't
//! notice any of that, since its frame rate stays the same.

use ruffle_render::matrix::Matrix;
use std::cell::Cell;
use swf::{Rectangle, Twips};

thread_local! {
    static IS_IMMEDIATE: Cell<bool> = const { Cell::new(false) };
}

/// As long as this exists, everything that moves is shown at its new place right away.
///
/// This is for what the user moves themselves, which would seem to lag behind otherwise.
pub struct ImmediateMotion {
    was_immediate: bool,
}

impl ImmediateMotion {
    pub fn start() -> Self {
        Self {
            was_immediate: IS_IMMEDIATE.replace(true),
        }
    }

    pub fn is_active() -> bool {
        IS_IMMEDIATE.get()
    }
}

impl Drop for ImmediateMotion {
    fn drop(&mut self) {
        IS_IMMEDIATE.set(self.was_immediate);
    }
}

/// The movement of whatever is being rendered.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    /// The number of times that the movie was rendered with new frames.
    frame: u32,

    /// Maps the current place, in the coordinates of the picture, to the previous one.
    to_previous: Matrix,

    /// Something that gets farther than this only counts as moving if it was already on its way.
    sudden_distance: Twips,
}

impl Motion {
    pub fn new(frame: u32, sudden_distance: Twips) -> Self {
        Self {
            frame,
            to_previous: Matrix::IDENTITY,
            sudden_distance,
        }
    }

    pub fn to_previous(&self) -> Matrix {
        self.to_previous
    }

    /// The movement of something that also moves by itself.
    ///
    /// `parent` is where the parent is now that its place is relative to. `visible_bounds` is the part
    /// of the picture that this can be seen in.
    pub fn moved_within(
        &self,
        parent: &Matrix,
        place: &RenderedPlace,
        visible_bounds: &Rectangle<Twips>,
    ) -> Self {
        let step = self.step(parent, place, visible_bounds);
        Self {
            to_previous: self.to_previous * step.unwrap_or(Matrix::IDENTITY),
            ..*self
        }
    }

    /// The movement of something that doesn't take part in the current one. Its place is that within
    /// the picture.
    pub fn moved_on_its_own(
        &self,
        place: &RenderedPlace,
        visible_bounds: &Rectangle<Twips>,
    ) -> Self {
        let step = self.step(&Matrix::IDENTITY, place, visible_bounds);
        Self {
            to_previous: step.unwrap_or(Matrix::IDENTITY),
            ..*self
        }
    }

    /// For something that doesn't take part in the current movement, and doesn't move by itself either.
    pub fn unmoved(&self) -> Self {
        Self {
            to_previous: Matrix::IDENTITY,
            ..*self
        }
    }

    /// Maps the current place to the previous one, unless it has jumped from there. Animations often
    /// consist of a strip of pictures that jumps from one to the next behind a mask.
    fn step(
        &self,
        parent: &Matrix,
        place: &RenderedPlace,
        visible_bounds: &Rectangle<Twips>,
    ) -> Option<Matrix> {
        /// About how much something changes that turns by 15 degrees.
        const MAX_CHANGE: f32 = 0.3;

        if !visible_bounds.is_valid() {
            return None;
        }
        let previous = *parent * place.previous;
        let current = *parent * place.current;
        let (x, y) = (previous.tx - current.tx, previous.ty - current.ty);
        if abs(x) > visible_bounds.width() / 4 || abs(y) > visible_bounds.height() / 4 {
            return None;
        }
        if abs(x).max(abs(y)) > self.sudden_distance {
            let before = *parent * place.before_previous;
            let (last_x, last_y) = (before.tx - previous.tx, before.ty - previous.ty);
            if abs(x - last_x) + abs(y - last_y) > (abs(x) + abs(y)) / 2 {
                return None;
            }
        }

        let size = current.a.abs() + current.b.abs() + current.c.abs() + current.d.abs();
        let change = (previous.a - current.a).abs()
            + (previous.b - current.b).abs()
            + (previous.c - current.c).abs()
            + (previous.d - current.d).abs();
        if change == 0.0 {
            Some(Matrix::translate(x, y))
        } else if change < size * MAX_CHANGE {
            Some(previous * current.inverse()?)
        } else {
            None
        }
    }
}

fn abs(distance: Twips) -> Twips {
    distance.max(-distance)
}

/// Where a display object was rendered.
#[derive(Clone, Copy, Debug)]
pub struct RenderedPlace {
    frame: u32,

    /// Tells what the matrices are relative to.
    parent: usize,
    current: Matrix,

    /// What it was in the two frames before that.
    previous: Matrix,
    before_previous: Matrix,
}

impl Default for RenderedPlace {
    fn default() -> Self {
        Self {
            frame: 0,
            parent: 0,
            current: Matrix::IDENTITY,
            previous: Matrix::IDENTITY,
            before_previous: Matrix::IDENTITY,
        }
    }
}

impl RenderedPlace {
    /// The place that follows on this one when the object is rendered.
    ///
    /// If this is about the same frame as before, its movement goes on, unless something other than
    /// a frame has moved the object in the meantime.
    pub fn next(
        &self,
        motion: &Motion,
        parent: usize,
        current: Matrix,
        is_immediate: bool,
    ) -> Self {
        let (previous, before_previous) = if self.parent != parent || is_immediate {
            (current, current)
        } else if self.frame == motion.frame && self.current == current {
            (self.previous, self.before_previous)
        } else if self.frame.wrapping_add(1) == motion.frame {
            (self.current, self.previous)
        } else {
            (current, current)
        };
        Self {
            frame: motion.frame,
            parent,
            current,
            previous,
            before_previous,
        }
    }

    pub fn has_moved(&self) -> bool {
        self.previous != self.current
    }
}
