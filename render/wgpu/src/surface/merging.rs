//! Draws several things at once that are blended with what's behind them in the same way.

use crate::surface::bounds::{Bounds, bounds_of};
use ruffle_render::commands::{Command, CommandList, RenderBlendMode};
use swf::BlendMode;

/// With less than this, there's not much to win.
const MIN_BLENDS: usize = 4;

/// How much of the area that two of them cover together can be shared by both, before they count as lying on top of each other.
const MAX_SHARED: f32 = 0.5;

/// How much larger than all of its parts together the area may get. The rest would be blended for nothing.
const MAX_WASTE: f32 = 2.0;

/// Joins blends that follow directly on one another, such as the countries on a map that all have a color. Each of them needs a few
/// render passes otherwise.
///
/// This is only the same as long as they don't overlap. It's not possible to tell that from their bounds alone, so this goes by
/// whether they are in about the same place. The edges between neighbors look slightly different.
pub fn merge_blends(mut commands: CommandList) -> CommandList {
    let blends = commands
        .commands
        .iter()
        .filter(|command| is_mergeable(command));
    if blends.count() < MIN_BLENDS {
        return commands;
    }
    let mut group = Group::default();
    let mut merged = Vec::with_capacity(commands.commands.len());
    for command in std::mem::take(&mut commands.commands) {
        let bounds = match &command {
            Command::Blend(content, _) if is_mergeable(&command) => bounds_of(content),
            _ => {
                group = Group::default();
                merged.push(command);
                continue;
            }
        };
        if let Some(Command::Blend(last, last_mode)) = merged.last_mut()
            && let Command::Blend(content, mode) = &command
            && last_mode == mode
            && group.accepts(bounds)
        {
            last.commands.extend_from_slice(&content.commands);
        } else {
            group = Group::default();
            merged.push(command);
        }
        group.add(bounds);
    }
    commands.commands = merged;
    commands
}

/// The others are either simple enough to be drawn directly, or are about what they are within.
fn is_mergeable(command: &Command) -> bool {
    let Command::Blend(_, RenderBlendMode::Builtin(mode)) = command else {
        return false;
    };
    matches!(
        mode,
        BlendMode::Overlay | BlendMode::HardLight | BlendMode::Lighten | BlendMode::Darken
    )
}

/// What has been joined so far.
#[derive(Default)]
struct Group {
    parts: Vec<Bounds>,
}

impl Group {
    fn accepts(&self, bounds: Bounds) -> bool {
        if self.parts.is_empty() || !size(bounds).is_finite() {
            return false;
        }
        let is_separate = |part: &Bounds| {
            let shared = size(part.intersection(bounds));
            shared <= (size(*part) + size(bounds) - shared) * MAX_SHARED
        };
        let all = self.parts.iter().fold(bounds, |all, part| all.union(*part));
        let parts = self.parts.iter().map(|part| size(*part)).sum::<f32>() + size(bounds);
        size(all) <= parts * MAX_WASTE && self.parts.iter().all(is_separate)
    }

    fn add(&mut self, bounds: Bounds) {
        self.parts.push(bounds);
    }
}

fn size(bounds: Bounds) -> f32 {
    if bounds.is_empty() {
        0.0
    } else {
        (bounds.x_max - bounds.x_min) * (bounds.y_max - bounds.y_min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_render::matrix::Matrix;
    use swf::{Color, Twips};

    fn area(x: f64, y: f64, size: f32, mode: BlendMode) -> Command {
        let matrix = Matrix::create_box(size, size, Twips::from_pixels(x), Twips::from_pixels(y));
        let color = Color::WHITE;
        let mut content = CommandList::new();
        content.commands = vec![Command::DrawRect { color, matrix }];
        Command::Blend(content, RenderBlendMode::Builtin(mode))
    }

    /// How many things there are in each of the blends that are left. Everything else counts as none.
    fn sizes(commands: Vec<Command>) -> Vec<usize> {
        let mut list = CommandList::new();
        list.commands = commands;
        let count = |command: &Command| match command {
            Command::Blend(content, _) => content.commands.len(),
            _ => 0,
        };
        merge_blends(list).commands.iter().map(count).collect()
    }

    #[test]
    fn neighbors_are_drawn_at_once() {
        let row = |y, mode| (0..5).map(move |i| area(f64::from(i) * 90.0, y, 100.0, mode));
        assert_eq!(sizes(row(0.0, BlendMode::Overlay).collect()), [5]);
        assert_eq!(
            sizes(row(0.0, BlendMode::Overlay).take(3).collect()),
            [1; 3]
        );
        assert_eq!(sizes(row(0.0, BlendMode::Multiply).collect()), [1; 5]);
        let both = row(0.0, BlendMode::Overlay).chain(row(0.0, BlendMode::HardLight));
        assert_eq!(sizes(both.collect()), [5, 5]);
    }

    #[test]
    fn whatever_lies_on_top_stays_separate() {
        let row = || (0..5).map(|i| area(f64::from(i) * 90.0, 0.0, 100.0, BlendMode::Overlay));
        assert_eq!(sizes(row().chain(row()).collect()), [5, 5]);
        let small_within_large = vec![area(300.0, 300.0, 50.0, BlendMode::Overlay)];
        let large = vec![area(0.0, 0.0, 900.0, BlendMode::Overlay)];
        let both = large.into_iter().chain(small_within_large).chain(row());
        assert_eq!(sizes(both.collect()), [7]);
    }

    #[test]
    fn something_between_them_stays_between_them() {
        let row = || (0..4).map(|i| area(f64::from(i) * 90.0, 0.0, 100.0, BlendMode::Overlay));
        let line = Command::DrawRect {
            color: Color::BLACK,
            matrix: Matrix::IDENTITY,
        };
        assert_eq!(sizes(row().chain([line]).chain(row()).collect()), [4, 0, 4]);
    }

    #[test]
    fn those_far_apart_stay_separate() {
        let corner = |i: i32| {
            area(
                f64::from(i) * 1000.0,
                f64::from(i) * 1000.0,
                50.0,
                BlendMode::Overlay,
            )
        };
        assert_eq!(sizes((0..4).map(corner).collect()), [1; 4]);
    }
}
