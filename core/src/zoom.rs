//! Lets the user zoom into the scene of a movie with two fingers, and out of it.
//!
//! This is for movies that have something large at the bottom, such as a map, that the user can drag. They know where they have
//! put it, and how far it can go before its edges come into view, but only for its usual size. So it's the layer around this
//! ground that gets another scale, which movies have no use for.
//!
//! The user sees the ground in the place where their fingers have left it. The movie sees the mouse wherever that has to be for
//! the movie to put its ground about there as well. That way it still knows which part is in view, and everything in the scene
//! reacts to clicks as usual.

use crate::context::UpdateContext;
use crate::display_object::{
    BoundsMode, DisplayObject, DisplayObjectPtr, TDisplayObject, TDisplayObjectContainer,
    TInteractiveObject,
};
use crate::inspect::{Inspector, Selector, is_within};
use crate::motion::ImmediateMotion;
use crate::player::pick_at;
use crate::windows::find_ground;
use ruffle_render::matrix::Matrix;
use std::ops::RangeInclusive;
use swf::{Point, Twips};

/// A place or a distance in pixels of the movie, from left to right and from top to bottom.
pub type Vector = [f64; 2];

const MIN_SCALE: f64 = 0.4;
const MAX_SCALE: f64 = 2.0;

/// What's this close to the usual scale once the fingers are gone was probably meant to be that.
pub const USUAL_SCALES: RangeInclusive<f64> = 0.94..=1.06;

/// A finger that doesn't get farther than this is about what's below it.
const TAP_DISTANCE: f64 = 10.0;

/// Fingers that are closer to each other than this can't be told apart well.
const MIN_FINGER_DISTANCE: f64 = 20.0;

/// How many frames a movie can take to move its ground to where the user has left it, and after how many without any movement
/// it's done with that.
const SETTLING_FRAMES: u32 = 40;
const QUIET_FRAMES: u32 = 5;

/// How many frames it can take until a new scene can be told from others, and how often to try that.
const OPENING_FRAMES: u32 = 200;
const OPENING_INTERVAL: u32 = 5;

/// Layers with more than this in them aren't for menus.
const MAX_MENUS: usize = 30;

/// How much is left after each frame of what the ground is away from its usual place at the usual scale.
const RETURN_RATE: f64 = 0.65;

fn vector(part: impl FnMut(usize) -> f64) -> Vector {
    std::array::from_fn(part)
}

fn distance(a: Vector, b: Vector) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn middle([a, b]: [Vector; 2]) -> Vector {
    vector(|i| (a[i] + b[i]) / 2.0)
}

/// Which scenes the user can zoom, and what they do with the current one.
#[derive(Default)]
pub struct SceneZoom {
    kinds: Vec<Kind>,

    /// What menus are like that the movie shows within a scene, and those that there are.
    menu_sign: Option<Selector>,
    menus: Vec<Menu>,
    is_paused: bool,
    scene: Option<Scene>,
    press: Option<Press>,

    /// There's nothing to zoom for the fingers that are down now.
    is_refused: bool,

    /// The number of frames when this was last updated.
    frame: u32,
}

/// Scenes with the same scale.
struct Kind {
    /// Finds something that is only there along with such a scene.
    sign: Selector,

    /// What the user has chosen for them.
    scale: f64,
}

/// How the user sees the current scene.
struct Scene {
    ground: *const DisplayObjectPtr,
    kind: Option<usize>,

    /// How many frames it has been there.
    age: u32,
    scale: f64,

    /// Where the ground is for the user, and where the movie had it the last time.
    place: Vector,
    movie_place: Vector,

    /// For how many more frames the movie may be about to move the ground to where the user has left it.
    settling: u32,
}

/// Something that has come up for what the user has clicked on.
struct Menu {
    object: *const DisplayObjectPtr,

    /// How the movie has it, and how this has left it.
    movie_matrix: Matrix,
    matrix: Matrix,

    /// Where the mouse was then, relative to the ground.
    place: Vector,
}

/// The mouse is down on something in the scene.
struct Press {
    /// Where the movie saw the mouse and had the ground when that began.
    mouse: Vector,
    movie_place: Vector,

    /// Where the finger and the ground were for the user when the finger began to move the scene.
    finger: Vector,
    place: Vector,
    is_moving: bool,
    pinch: Option<Pinch>,
}

struct Pinch {
    /// What's in the middle between the fingers, relative to the ground at its usual scale.
    center: Vector,

    /// How far the fingers were from each other at first, and the scale that the scene had then.
    distance: f64,
    scale: f64,

    /// Where the middle was last.
    middle: Vector,
}

/// The ground as the movie has it.
struct Ground<'gc> {
    object: DisplayObject<'gc>,
    layer: DisplayObject<'gc>,
    place: Vector,

    /// The area that it covers, relative to its place.
    min: Vector,
    max: Vector,

    /// The part of the movie that is in view.
    view_min: Vector,
    view_max: Vector,
}

impl<'gc> Ground<'gc> {
    fn find(context: &UpdateContext<'gc>) -> Option<Self> {
        let object = find_ground(context.stage)?;
        let layer = object.parent()?;
        let matrix = object.base().matrix();
        let has_usual_scale =
            |matrix: Matrix| (matrix.a, matrix.b, matrix.c, matrix.d) == (1.0, 0.0, 0.0, 1.0);
        // Movies can also have a scale of their own for a scene, for example in battles
        if !has_usual_scale(matrix) || layer.parent()?.local_to_global_matrix() != Matrix::IDENTITY
        {
            return None;
        }
        // The lowest part is a picture of all of it
        let picture = object
            .as_container()?
            .iter_render_list()
            .map(|part| part.base().matrix() * part.self_bounds(BoundsMode::Engine))
            .find(|bounds| bounds.is_valid() && bounds.width() > Twips::ZERO)?;
        let view = context.stage.view_bounds();
        let ground = Self {
            object,
            layer,
            place: [matrix.tx.to_pixels(), matrix.ty.to_pixels()],
            min: [picture.x_min.to_pixels(), picture.y_min.to_pixels()],
            max: [picture.x_max.to_pixels(), picture.y_max.to_pixels()],
            view_min: [view.x_min.to_pixels(), view.y_min.to_pixels()],
            view_max: [view.x_max.to_pixels(), view.y_max.to_pixels()],
        };
        (ground.covering_scale() <= 1.0).then_some(ground)
    }

    /// The smallest scale at which it covers all of the view.
    fn covering_scale(&self) -> f64 {
        let covering =
            |i: usize| (self.view_max[i] - self.view_min[i]) / (self.max[i] - self.min[i]);
        covering(0).max(covering(1))
    }

    fn scales(&self) -> (f64, f64) {
        (self.covering_scale().max(MIN_SCALE), MAX_SCALE)
    }

    /// Where the user sees the ground if the movie has it at `place`, and the scale is about the middle of the view.
    fn seen_place(&self, place: Vector, scale: f64) -> Vector {
        vector(|i| place[i] * scale + (self.view_min[i] + self.view_max[i]) / 2.0 * (1.0 - scale))
    }

    /// The other way round.
    fn movie_place(&self, seen: Vector, scale: f64) -> Vector {
        vector(|i| (seen[i] - (self.view_min[i] + self.view_max[i]) / 2.0 * (1.0 - scale)) / scale)
    }

    /// The closest place where its edges are out of view.
    fn clamp(&self, seen: Vector, scale: f64) -> Vector {
        vector(|i| {
            let lowest = self.view_max[i] - scale * self.max[i];
            let highest = self.view_min[i] - scale * self.min[i];
            if lowest > highest {
                (lowest + highest) / 2.0
            } else {
                seen[i].clamp(lowest, highest)
            }
        })
    }
}

impl Scene {
    fn new(ground: &Ground<'_>) -> Self {
        Self {
            ground: ground.object.as_ptr(),
            kind: None,
            age: 0,
            scale: 1.0,
            place: ground.place,
            movie_place: ground.place,
            settling: 0,
        }
    }

    /// Whether the user sees it like the movie has it.
    fn is_usual(&self) -> bool {
        self.scale == 1.0 && self.place == self.movie_place
    }

    fn set_scale(&mut self, scale: f64, ground: &Ground<'_>) {
        let (min, max) = ground.scales();
        self.scale = if scale == 1.0 {
            1.0
        } else {
            scale.clamp(min, max)
        };
        self.place = match self.scale {
            1.0 => ground.place,
            scale => ground.clamp(ground.seen_place(ground.place, scale), scale),
        };
        self.settling = 0;
    }

    /// Goes along with a movement of the movie's own, for example when that shows a certain place. Those are about the middle of
    /// the view, so that's where the scene gets by that, unless it would show what's beyond the edge.
    fn follow(&mut self, ground: &Ground<'_>, is_new_frame: bool) {
        let before = ground.seen_place(self.movie_place, self.scale);
        let now = ground.seen_place(ground.place, self.scale);
        let place = vector(|i| {
            let away = self.place[i] - before[i];
            let mut rest = (away.abs() - (now[i] - before[i]).abs()).max(0.0);
            if self.scale == 1.0 && is_new_frame {
                rest *= RETURN_RATE;
            }
            now[i] + if rest < 0.5 { 0.0 } else { rest.copysign(away) }
        });
        self.place = match self.scale {
            // The movie takes care of this itself
            1.0 => place,
            scale => ground.clamp(place, scale),
        };
    }

    /// Has everything drawn where the user is meant to see it.
    fn apply(&self, ground: &Ground<'_>, by_user: bool) {
        // What the user moves would lag behind otherwise
        let _immediate_motion = by_user.then(ImmediateMotion::start);
        let offset = vector(|i| self.place[i] - self.scale * ground.place[i]);
        let mut matrix = Matrix::scale(self.scale as f32, self.scale as f32);
        matrix.tx = Twips::from_pixels(offset[0]);
        matrix.ty = Twips::from_pixels(offset[1]);
        if ground.layer.base().matrix() != matrix {
            ground.layer.set_matrix(matrix);
            ground.layer.set_transformed_by_script(true);
            ground.layer.invalidate_cached_bitmap();
        }
        if by_user {
            // Both have to get there at the same time
            ground.object.set_matrix(ground.object.base().matrix());
        }
    }
}

impl Press {
    /// Where the movie has to see the mouse to put its ground where the user has it.
    fn mouse(&self, scene: &Scene, ground: &Ground<'_>) -> Vector {
        let target = ground.movie_place(scene.place, scene.scale);
        vector(|i| self.mouse[i] + target[i] - self.movie_place[i])
    }
}

impl SceneZoom {
    /// Sets which scenes the user can zoom, by something that is only there along with each of them, and what menus in them are like.
    pub fn set_scenes(&mut self, signs: Vec<Selector>, menu_sign: Option<Selector>) {
        self.menu_sign = menu_sign;
        self.kinds = signs
            .into_iter()
            .map(|sign| Kind { sign, scale: 1.0 })
            .collect();
    }

    /// For as long as this is paused, everything has its usual scale.
    pub fn set_paused(&mut self, is_paused: bool, context: &mut UpdateContext<'_>) {
        if std::mem::replace(&mut self.is_paused, is_paused) == is_paused {
            return;
        }
        self.press = None;
        let Some(ground) = Ground::find(context) else {
            return;
        };
        self.enter(&ground);
        if let Some(scene) = &mut self.scene {
            let scale = scene.kind.map_or(1.0, |kind| self.kinds[kind].scale);
            scene.set_scale(if is_paused { 1.0 } else { scale }, &ground);
            scene.apply(&ground, false);
        }
        self.fit_menus(context, &ground);
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub fn is_pinching(&self) -> bool {
        self.press
            .as_ref()
            .is_some_and(|press| press.pinch.is_some())
    }

    /// How much larger than usual the scene is.
    pub fn scale(&self) -> f64 {
        self.scene.as_ref().map_or(1.0, |scene| scene.scale)
    }

    /// Notices when there's another scene.
    fn enter(&mut self, ground: &Ground<'_>) {
        match &mut self.scene {
            Some(scene) if scene.ground == ground.object.as_ptr() => {
                if scene.is_usual() {
                    scene.place = ground.place;
                    scene.movie_place = ground.place;
                }
            }
            scene => {
                *scene = Some(Scene::new(ground));
                self.press = None;
            }
        }
    }

    fn find_kind(&self, context: &mut UpdateContext<'_>) -> Option<usize> {
        let mut inspector = Inspector::new(context);
        self.kinds.iter().position(|kind| inspector.has(&kind.sign))
    }

    /// Has to be called ahead of each picture that is drawn, with the number of frames that have run so far.
    pub fn update(&mut self, context: &mut UpdateContext<'_>, frame: u32) {
        let is_new_frame = std::mem::replace(&mut self.frame, frame) != frame;
        let is_used = self.kinds.iter().any(|kind| kind.scale != 1.0)
            || !self.menus.is_empty()
            || self.scene.as_ref().is_some_and(|scene| !scene.is_usual());
        if self.is_paused || !is_used {
            return;
        }
        let Some(ground) = Ground::find(context) else {
            self.scene = None;
            self.press = None;
            return;
        };
        self.enter(&ground);
        let kind = match &self.scene {
            Some(scene)
                if scene.kind.is_none()
                    && is_new_frame
                    && scene.age < OPENING_FRAMES
                    && scene.age.is_multiple_of(OPENING_INTERVAL) =>
            {
                self.find_kind(context)
            }
            _ => None,
        };
        let Some(scene) = &mut self.scene else { return };
        scene.age += u32::from(is_new_frame);
        if let Some(kind) = kind {
            scene.kind = Some(kind);
            if self.press.is_none() && self.kinds[kind].scale != 1.0 {
                scene.set_scale(self.kinds[kind].scale, &ground);
            }
        }

        let is_held = self.press.as_ref().is_some_and(|press| press.is_moving);
        let is_by_user = is_held || scene.settling > 0;
        if !is_by_user {
            scene.follow(&ground, is_new_frame);
        } else if scene.scale != 1.0 {
            // The view can have another size now
            scene.place = ground.clamp(scene.place, scene.scale);
        }
        if is_new_frame && !is_held && scene.settling > 0 {
            if ground.place == scene.movie_place {
                scene.settling = scene.settling.min(QUIET_FRAMES);
            }
            scene.settling -= 1;
        }
        scene.movie_place = ground.place;
        scene.apply(&ground, is_by_user);
        self.fit_menus(context, &ground);
    }

    /// Has menus keep their usual size where they would get too small to hit. Movies can close a menu once the mouse is outside of the
    /// size that it has for them, so it's no good to do the same for larger ones.
    fn fit_menus<'gc>(&mut self, context: &mut UpdateContext<'gc>, ground: &Ground<'gc>) {
        let (Some(sign), Some(scene)) = (&self.menu_sign, &self.scene) else {
            return;
        };
        if scene.scale >= 1.0 && self.menus.is_empty() {
            return;
        }
        let mouse = [context.mouse_position.x, context.mouse_position.y].map(Twips::to_pixels);
        let place = vector(|i| (mouse[i] - scene.place[i]) / scene.scale);
        let mut candidates = Vec::new();
        for layer in children(ground.object) {
            let parts = children(layer);
            if parts.len() <= MAX_MENUS {
                candidates.extend(parts);
            }
        }
        let mut inspector = Inspector::new(context);
        candidates.retain(|object| inspector.is_like(*object, sign));

        let scale = (1.0 / scene.scale).max(1.0) as f32;
        let last = std::mem::take(&mut self.menus);
        for object in candidates {
            let current = object.base().matrix();
            let known = last.iter().find(|menu| menu.object == object.as_ptr());
            let place = known.map_or(place, |menu| menu.place);
            let movie_matrix = known
                .filter(|menu| menu.matrix == current)
                .map_or(current, |menu| menu.movie_matrix);
            let [x, y] = place.map(Twips::from_pixels);
            let matrix = if scale == 1.0 {
                movie_matrix
            } else {
                Matrix::translate(x, y)
                    * Matrix::scale(scale, scale)
                    * Matrix::translate(-x, -y)
                    * movie_matrix
            };
            if matrix != current {
                object.set_matrix(matrix);
                object.set_transformed_by_script(true);
                object.invalidate_cached_bitmap();
            }
            if scale != 1.0 {
                self.menus.push(Menu {
                    object: object.as_ptr(),
                    movie_matrix,
                    matrix,
                    place,
                });
            }
        }
    }

    /// Notes that the mouse has gone down there, once the movie has reacted to that.
    pub fn press(&mut self, context: &mut UpdateContext<'_>, mouse: Vector) {
        self.press = None;
        self.is_refused = false;
        if self.is_paused || self.kinds.is_empty() {
            return;
        }
        let Some(pressed) = context.mouse_data.pressed else {
            return;
        };
        let Some(ground) = Ground::find(context) else {
            return;
        };
        if !is_within(pressed.as_displayobject(), ground.object) {
            return;
        }
        self.enter(&ground);
        self.press = self.scene.as_mut().map(|scene| {
            // What comes next can also be a movement of the movie's own
            scene.settling = 0;
            Press {
                mouse,
                movie_place: ground.place,
                finger: mouse,
                place: scene.place,
                is_moving: false,
                pinch: None,
            }
        });
    }

    /// Moves the scene along with a finger. Returns where the movie has to see the mouse, unless that's where the finger is.
    pub fn drag(&mut self, context: &mut UpdateContext<'_>, finger: Vector) -> Option<Vector> {
        let (Some(press), Some(scene)) = (&mut self.press, &mut self.scene) else {
            return None;
        };
        if !press.is_moving {
            if scene.scale == 1.0 {
                return None;
            }
            if distance(finger, press.finger) <= TAP_DISTANCE {
                return Some(press.mouse);
            }
            press.is_moving = true;
            press.finger = finger;
            press.place = scene.place;
        }
        let ground = Ground::find(context).filter(|g| g.object.as_ptr() == scene.ground)?;
        let place = vector(|i| press.place[i] + finger[i] - press.finger[i]);
        scene.place = ground.clamp(place, scene.scale);
        Some(press.mouse(scene, &ground))
    }

    /// Notes that the mouse goes up. Returns whether that's the end of a movement, which isn't a click on anything.
    pub fn release(&mut self) -> bool {
        let is_moving = self.press.take().is_some_and(|press| press.is_moving);
        if is_moving && let Some(scene) = &mut self.scene {
            scene.settling = SETTLING_FRAMES;
        }
        is_moving
    }

    /// Whether two fingers that have this in their middle can zoom what's there.
    pub fn can_pinch(&mut self, context: &mut UpdateContext<'_>, middle: Vector) -> bool {
        self.is_refused = self.is_refused || !self.is_on_scene(context, middle);
        !self.is_refused
    }

    fn is_on_scene(&mut self, context: &mut UpdateContext<'_>, middle: Vector) -> bool {
        if self.is_paused || self.kinds.is_empty() {
            return false;
        }
        let Some(ground) = Ground::find(context) else {
            return false;
        };
        self.enter(&ground);
        if self.press.is_none() {
            let point = Point::from_pixels(middle[0], middle[1]);
            let below = pick_at(context, point, false);
            if !below.is_some_and(|below| is_within(below.as_displayobject(), ground.object)) {
                return false;
            }
        }
        let kind = match &self.scene {
            Some(Scene {
                kind: Some(kind), ..
            }) => Some(*kind),
            _ => self.find_kind(context),
        };
        if let Some(scene) = &mut self.scene {
            scene.kind = kind;
        }
        kind.is_some()
    }

    /// Moves and scales the scene along with two fingers. The mouse has to be down on it. Returns where the movie has to see it.
    pub fn pinch(
        &mut self,
        context: &mut UpdateContext<'_>,
        fingers: [Vector; 2],
    ) -> Option<Vector> {
        let (press, scene) = (self.press.as_mut()?, self.scene.as_mut()?);
        let ground = Ground::find(context).filter(|g| g.object.as_ptr() == scene.ground)?;
        let middle = middle(fingers);
        let distance = distance(fingers[0], fingers[1]).max(MIN_FINGER_DISTANCE);
        press.is_moving = true;
        let pinch = press.pinch.get_or_insert_with(|| Pinch {
            center: vector(|i| (middle[i] - scene.place[i]) / scene.scale),
            distance,
            scale: scene.scale,
            middle,
        });
        pinch.middle = middle;
        let (min, max) = ground.scales();
        scene.scale = (pinch.scale * distance / pinch.distance).clamp(min, max);
        let place = vector(|i| middle[i] - scene.scale * pinch.center[i]);
        scene.place = ground.clamp(place, scene.scale);
        Some(press.mouse(scene, &ground))
    }

    /// Has the scene follow only this finger from now on. Returns where the movie has to see the mouse.
    pub fn end_pinch(&mut self, context: &mut UpdateContext<'_>, finger: Vector) -> Option<Vector> {
        self.is_refused = false;
        let (press, scene) = (self.press.as_mut()?, self.scene.as_mut()?);
        let pinch = press.pinch.take()?;
        let ground = Ground::find(context).filter(|g| g.object.as_ptr() == scene.ground)?;
        if USUAL_SCALES.contains(&scene.scale) {
            scene.scale = 1.0;
            let place = vector(|i| pinch.middle[i] - pinch.center[i]);
            scene.place = ground.clamp(place, 1.0);
        }
        if let Some(kind) = scene.kind {
            self.kinds[kind].scale = scene.scale;
        }
        press.finger = finger;
        press.place = scene.place;
        Some(press.mouse(scene, &ground))
    }
}

fn children(parent: DisplayObject<'_>) -> Vec<DisplayObject<'_>> {
    parent
        .as_container()
        .map_or_else(Vec::new, |parent| parent.iter_render_list().collect())
}
