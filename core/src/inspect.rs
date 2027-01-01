//! Tells tools outside of the movie what's on the stage, and finds it there again.
//!
//! Movies get updated, and in some of them most names have been made unreadable, differently each time.
//! Descriptions keep such names apart from others. A `Selector` only consists of what is likely to last:
//! readable names, texts, the addresses of pictures, and the movie's own data about something.
//!
//! Almost all of this only reads. But numbers that the movie keeps in objects of their own are asked for their
//! value, and there are ways to fill in text fields and to have countdowns be over sooner.

mod countdown;
mod record;
mod selector;

pub use countdown::Countdowns;
pub use selector::{Selector, SelectorError};

use crate::avm2::globals::slots::flash_events_event_dispatcher as dispatcher_slots;
use crate::avm2::object::{ClassObject, Object, TObject as _};
use crate::avm2::property::Property;
use crate::avm2::{Activation, Class, DynamicKey, FunctionArgs, Value};
use crate::bitmap::operations::get_pixel32;
use crate::context::UpdateContext;
use crate::display_object::{
    BoundsMode, DisplayObject, DisplayObjectPtr, HitTestOptions, InteractiveObject, TDisplayObject,
    TDisplayObjectContainer, TInteractiveObject, TextSelection,
};
use crate::events::TextControlCode;
use crate::string::{AvmString, WStr, WString};
use either::Either;
use fnv::{FnvHashMap, FnvHashSet};
use rand::SeedableRng;
use rand::rngs::{SmallRng, SysRng};
use rand::seq::IndexedRandom;
use ruffle_render::blend::ExtendedBlendMode;
use ruffle_render::filters::Filter;
use selector::{Comparison, Condition, Path, Place, Relation, Step, matches};
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
use swf::{Point, Rectangle, Twips};

/// How deep to look into objects within objects, how many parts of one to show, and how many of all that
/// belong to one description.
const MAX_DEPTH: u32 = 3;
const MAX_PARTS: usize = 80;
const MAX_ALL_PARTS: usize = 700;

/// How much of a text to show, and how much of one makes sense in a selector.
const MAX_TEXT: usize = 200;
const MAX_LABEL: usize = 24;

/// Larger pictures count as opaque, because it takes too long to look for holes in them.
const MAX_PICTURE: u32 = 1024 * 1024;

/// Whether a name looks like somebody has chosen it. Tools that make names unreadable use characters that
/// aren't allowed in a script, so that they can't be the same as a real name.
fn is_readable(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// The same for instances. Those without a name get one with a number.
fn is_lasting_name(name: &str) -> bool {
    let is_automatic = ["instance", "root"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
    });
    is_readable(name) && !is_automatic
}

/// The same for classes. The authoring tool makes up some for symbols that only have a script, such as
/// `Menu_fla.Timeline_13`, and counts them all.
fn is_lasting_class(class: Class<'_>) -> bool {
    let name = class.name();
    let package = name.namespace().as_uri_opt();
    let is_made_up = package.is_some_and(|package| package.to_utf8_lossy().ends_with("_fla"));
    !is_made_up && is_readable(&name.local_name().to_utf8_lossy())
}

/// Makes a text a single line without any more space than necessary.
fn tidy(text: &WStr) -> String {
    let text = text.to_utf8_lossy();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn shorten(mut text: String, max: usize) -> String {
    if let Some((end, _)) = text.char_indices().nth(max) {
        text.truncate(end);
        text.push('…');
    }
    text
}

/// A pattern for a text that has other numbers the next time.
fn lasting_text(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        result.push_str(&rest[..start]);
        result.push('*');
        rest = rest[start..].trim_start_matches(|c: char| c.is_ascii_digit() || ",.:/".contains(c));
    }
    result + rest
}

/// The address of a picture without what changes from one version of a movie to the next.
fn lasting_address(address: &str) -> String {
    let address = address.split(['?', '#']).next().unwrap_or_default();
    // The last folder is often what tells pictures with the same name apart
    let start = address.rmatch_indices('/').nth(1).map_or(0, |(at, _)| at);
    let mut result = String::new();
    if start > 0 {
        result.push('*');
    }
    let mut digits = String::new();
    for c in address[start..].chars().chain(['\0']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        // This is long enough for a date
        result.push_str(if digits.len() < 6 { &digits } else { "*" });
        digits.clear();
        if c != '\0' {
            result.push(c);
        }
    }
    result
}

/// A selector for something that was pointed at.
struct Selected {
    path: Path,

    /// How many objects are like this, apart from their order, and which one of them it is.
    number: usize,
    place: usize,

    /// What this relies on: what the object itself is like, something that's wrapped around it, its
    /// `contents`, or only the `order` of things.
    basis: &'static str,

    /// How many levels the wrapper is above the object.
    level: usize,
}

/// How much of what there is on the stage.
#[derive(Default)]
struct Census {
    /// All of them, and those that aren't hidden.
    kinds: BTreeMap<&'static str, [u32; 2]>,
    deepest: usize,
    playing: u32,
    filtered: u32,
    cached: u32,
    blended: u32,
    masked: u32,
    pixels: u64,
}

/// Something on the stage, with the number of objects in it.
#[derive(Default)]
struct Part {
    name: String,
    count: u32,

    /// How many of them are directly in this one.
    children: usize,
    parts: Vec<Self>,
}

impl Part {
    /// Smaller parts don't matter.
    const MIN: u32 = 20;

    fn describe(&self, whole: u32, level: usize, text: &mut String) {
        use std::fmt::Write;

        let (count, children) = (self.count, self.children);
        let _ = writeln!(
            text,
            "{:1$}{count} in {2} ({children} parts)",
            "",
            level * 2,
            self.name
        );
        for part in &self.parts {
            if part.count * 25 >= whole {
                part.describe(whole, level + 1, text);
            }
        }
    }
}

/// Looks at the stage for one description.
pub struct Inspector<'a, 'gc> {
    activation: Activation<'a, 'gc>,

    /// Where the classes have the field that a selector asks for.
    slots: FnvHashMap<(*const (), String), Option<usize>>,

    /// How many parts of objects the current description has so far.
    parts: usize,
}

impl<'a, 'gc> Inspector<'a, 'gc> {
    pub fn new(context: &'a mut UpdateContext<'gc>) -> Self {
        let domain = context.avm2.stage_domain();
        Self {
            activation: Activation::from_domain(context, domain),
            slots: Default::default(),
            parts: 0,
        }
    }

    fn context(&mut self) -> &mut UpdateContext<'gc> {
        self.activation.context
    }

    fn stage(&self) -> DisplayObject<'gc> {
        self.activation.context.stage.into()
    }

    /// Describes what is at this place of the picture, given in its pixels. `target` is what a click there
    /// gets to, and `picture` what can be seen. Those are often parts of the same thing. `element` tells which
    /// one is more likely to be meant, and how to select it.
    pub fn at(&mut self, x: f64, y: f64) -> Json {
        let point = self.context().stage.inverse_view_matrix() * Point::from_pixels(x, y);
        let target = self.pick(point).map(|target| target.as_displayobject());
        let picture = self.visible_at(self.stage(), point);
        self.parts = 0;
        json!({
            "element": self.describe_element(target, picture),
            "target": target.map(|target| self.describe_place(target)),
            "picture": picture.map(|picture| self.describe_place(picture)),
        })
    }

    /// Describes everything that fits the selector and isn't hidden. The keys are for values to add, like those
    /// in a selector. With `*`, all of the movie's data is added. A leading `!point` skips finding a click
    /// point for each result, without changing which objects match `:clickable` or `:direct`.
    pub fn find(&mut self, selector: &Selector, keys: &[&str]) -> Json {
        let found = self.find_all(selector);
        let (points, keys) = match keys {
            ["!point", rest @ ..] => (false, rest),
            _ => (true, keys),
        };
        found
            .into_iter()
            .map(|object| self.describe_found(object, keys, points))
            .collect()
    }

    /// Whether something fits the selector and isn't hidden.
    pub fn has(&mut self, selector: &Selector) -> bool {
        !self.find_all(selector).is_empty()
    }

    /// Whether the object itself is like what a selector ends with, wherever it is.
    pub(crate) fn is_like(&mut self, object: DisplayObject<'gc>, selector: &Selector) -> bool {
        let mut last_steps = selector.paths.iter().filter_map(|path| path.last());
        last_steps.any(|step| self.fits_all(object, &step.conditions))
    }

    /// A point in pixels where a click reaches the only object that fits, without going to a sibling.
    pub fn direct_point(&mut self, selector: &Selector) -> Option<[f64; 2]> {
        match self.find_all(selector).as_slice() {
            [object] => self.click_point(*object, true),
            _ => None,
        }
    }

    /// Puts a text into the only field that fits, instead of what's in there, like somebody who types it. The field
    /// doesn't get the focus for that. Returns whether there's such a field where a click would get to it.
    pub fn fill(&mut self, selector: &Selector, text: &str) -> bool {
        let found = self.find_all(selector);
        let [object] = found.as_slice() else {
            return false;
        };
        let field = object.as_edit_text().filter(|field| field.is_editable());
        let Some(field) = field.filter(|_| self.click_point(*object, true).is_some()) else {
            return false;
        };
        // This has to be a single change. Some movies put something else into a field as soon as it's empty, and
        // the text would only be added to that.
        field.set_selection(Some(TextSelection::for_range(0, field.text_length())));
        if text.is_empty() {
            field.text_control_input(TextControlCode::Delete, self.context());
        } else {
            field.text_input(text.to_string(), self.context());
        }
        true
    }

    /// Lists the parts of everything that fits the selector, with one line for each of them.
    pub fn outline(&mut self, selector: &Selector, depth: u32) -> String {
        let mut lines = String::new();
        for object in self.find_all(selector) {
            self.add_outline(object, 0, depth, &mut lines);
        }
        lines
    }

    fn add_outline(
        &mut self,
        object: DisplayObject<'gc>,
        level: u32,
        depth: u32,
        lines: &mut String,
    ) {
        use std::fmt::Write;

        let classes = self.class_names(object);
        let _ = write!(lines, "{:1$}{2}", "", level as usize * 2, classes.join(":"));
        if let Some(name) = object.name() {
            let _ = write!(lines, " #{name}");
        }
        if let Some(text) = self.own_text(object) {
            let _ = write!(lines, " {:?}", shorten(text, MAX_TEXT));
        }
        if let Some(picture) = self.own_picture(object) {
            let _ = write!(lines, " <{picture}>");
        }
        let [x, y, width, height] = self.rectangle(object);
        let _ = write!(lines, " {x},{y} {width}x{height}");
        if !object.visible() {
            lines.push_str(" hidden");
        }
        let children = self.children(object);
        if level >= depth && children.len() != 0 {
            let _ = write!(lines, " +{}", children.len());
        }
        lines.push('\n');
        if level < depth {
            for child in children {
                self.add_outline(child, level + 1, depth, lines);
            }
        }
    }

    /// Counts what's on the stage, and tells which parts of it have most of that. This is only about how much
    /// work it is to show all of it.
    pub fn census(&mut self) -> String {
        use std::fmt::Write;

        let mut census = Census::default();
        let whole = self.count(self.stage(), true, 0, &mut census);
        let kinds = census
            .kinds
            .iter()
            .map(|(kind, [all, shown])| format!("{all} {kind} ({shown} shown)"));
        let mut text = format!(
            "stage: {} objects, up to {} levels deep: {}\n",
            whole.count,
            census.deepest,
            kinds.collect::<Vec<_>>().join(", "),
        );
        let _ = writeln!(
            text,
            "of those shown: {} clips play, {} have filters, {} are cached, {} blend, {} are masked; \
             pictures have {:.1} million pixels",
            census.playing,
            census.filtered,
            census.cached,
            census.blended,
            census.masked,
            census.pixels as f64 / 1e6,
        );
        let context = self.context();
        let mut listeners: Vec<_> = context.avm2.broadcast_listeners().collect();
        listeners.sort_unstable_by_key(|(_, count)| std::cmp::Reverse(*count));
        let listeners = listeners
            .iter()
            .map(|(event, count)| format!("{count} to {event}"));
        let listeners = listeners.collect::<Vec<_>>().join(", ");
        let _ = writeln!(
            text,
            "listening: {listeners}; {} timers",
            context.timers.len()
        );
        whole.describe(whole.count, 0, &mut text);
        text
    }

    fn count(
        &mut self,
        object: DisplayObject<'gc>,
        is_shown: bool,
        level: usize,
        census: &mut Census,
    ) -> Part {
        let is_shown = is_shown && object.visible();
        let kind = match object {
            DisplayObject::Stage(_) => "stage",
            DisplayObject::Bitmap(bitmap) => {
                if is_shown {
                    let [width, height] = [bitmap.bitmap_width(), bitmap.bitmap_height()];
                    census.pixels += u64::from(width) * u64::from(height);
                }
                "bitmaps"
            }
            DisplayObject::Avm1Button(_) | DisplayObject::Avm2Button(_) => "buttons",
            DisplayObject::EditText(_) => "text fields",
            DisplayObject::TextLine(_) | DisplayObject::Text(_) => "texts",
            DisplayObject::Graphic(_) | DisplayObject::MorphShape(_) => "shapes",
            DisplayObject::MovieClip(clip) => {
                census.playing += u32::from(is_shown && clip.playing() && clip.header_frames() > 1);
                "clips"
            }
            DisplayObject::Video(_) => "videos",
            DisplayObject::LoaderDisplay(_) => "loaders",
        };
        let [all, shown] = census.kinds.entry(kind).or_default();
        *all += 1;
        if is_shown {
            *shown += 1;
            census.filtered += u32::from(!object.filters().is_empty());
            census.cached += u32::from(object.is_bitmap_cached());
            census.blended += u32::from(object.blend_mode() != ExtendedBlendMode::Normal);
            census.masked += u32::from(object.masker().is_some());
        }
        census.deepest = census.deepest.max(level);

        let children = self.children(object);
        let mut part = Part {
            count: 1,
            children: children.len(),
            ..Part::default()
        };
        for child in children {
            let child = self.count(child, is_shown, level + 1, census);
            part.count += child.count;
            if child.count >= Part::MIN {
                part.parts.push(child);
            }
        }
        if part.count >= Part::MIN {
            part.name = self
                .class_names(object)
                .into_iter()
                .next()
                .unwrap_or_default();
            if let Some(name) = object.name() {
                part.name += &format!(" #{name}");
            }
            if !is_shown {
                part.name += " hidden";
            }
        }
        part
    }

    /// What the movie would consider to be clicked at this place of the stage.
    fn pick(&mut self, point: Point<Twips>) -> Option<InteractiveObject<'gc>> {
        crate::player::pick_at(self.context(), point, false)
    }

    /// The parts of an object that can be seen at the moment, except for its own drawing.
    fn children(
        &self,
        object: DisplayObject<'gc>,
    ) -> impl DoubleEndedIterator<Item = DisplayObject<'gc>> + ExactSizeIterator + use<'gc> {
        // The render iterator already holds a snapshot. A selector can walk thousands of
        // containers, so don't allocate a second copy of each list.
        if let Some(button) = object.as_avm2_button() {
            let state = button.get_state_child(button.state().into());
            Either::Left(state.into_iter())
        } else if let Some(container) = object.as_container() {
            Either::Right(container.iter_render_list())
        } else {
            Either::Left(None.into_iter())
        }
    }

    /// The object in front of all others at this place of the stage, as far as it can be seen.
    fn visible_at(
        &mut self,
        object: DisplayObject<'gc>,
        point: Point<Twips>,
    ) -> Option<DisplayObject<'gc>> {
        let is_mask = object.maskee().is_some() || object.clip_depth() > 0;
        if !object.visible() || object.alpha() <= 0.0 || is_mask {
            return None;
        }
        if !object.global_in_scroll_rect(point) {
            return None;
        }
        if let Some(masker) = object.masker()
            && !masker.hit_test_shape(self.context(), point, HitTestOptions::empty())
        {
            return None;
        }
        let children: Vec<_> = self.children(object).collect();
        for (i, child) in children.iter().enumerate().rev() {
            let is_covered = children[..i].iter().any(|mask| {
                let range = mask.depth() + 1..=mask.clip_depth();
                range.contains(&child.depth())
                    && !mask.hit_test_shape(self.context(), point, HitTestOptions::empty())
            });
            if !is_covered && let Some(found) = self.visible_at(*child, point) {
                return Some(found);
            }
        }
        if object.as_stage().is_some() {
            return None;
        }
        let options = HitTestOptions::MOUSE_PICK | HitTestOptions::SKIP_CHILDREN;
        (object.hit_test_shape(self.context(), point, options) && self.is_opaque(object, point))
            .then_some(object)
    }

    /// Bitmaps count as rectangles otherwise, although many have a transparent background.
    fn is_opaque(&mut self, object: DisplayObject<'gc>, point: Point<Twips>) -> bool {
        let Some(bitmap) = object.as_bitmap() else {
            return true;
        };
        let data = bitmap.bitmap_data();
        if !data.transparency() || data.width() * data.height() > MAX_PICTURE {
            return true;
        }
        let Some(point) = object.global_to_local(point) else {
            return false;
        };
        let (x, y) = (point.x.to_pixels() as u32, point.y.to_pixels() as u32);
        get_pixel32(data, self.context().renderer, x, y) >> 24 != 0
    }

    /// The part of the stage that an object covers, as far as masks let it through.
    fn visible_bounds(&self, object: DisplayObject<'gc>) -> Option<Rectangle<Twips>> {
        let mut bounds = self.unmasked_bounds(object)?;
        for container in std::iter::successors(object.parent(), |object| object.parent()) {
            bounds = through_mask(container, bounds)?;
        }
        Some(bounds)
    }

    /// The same without the masks of the containers around it.
    fn unmasked_bounds(&self, object: DisplayObject<'gc>) -> Option<Rectangle<Twips>> {
        let children = self.children(object);
        let mut bounds = if children.len() == 0 {
            object.debug_rect_bounds()
        } else {
            // What the container has drawn itself
            object.local_to_global_matrix() * object.self_bounds(BoundsMode::Engine)
        };
        for child in children {
            let is_mask = child.maskee().is_some() || child.clip_depth() > 0;
            if !is_mask
                && child.visible()
                && let Some(part) = self.unmasked_bounds(child)
            {
                bounds = bounds.union(&part);
            }
        }
        // Some buttons have nothing but an area that can be clicked, in front of a picture of a button.
        if !bounds.is_valid()
            && let Some(button) = object.as_avm2_button()
        {
            bounds = button.highlight_bounds();
        }
        through_mask(object, bounds).filter(|bounds| bounds.is_valid())
    }

    /// Where an object can be seen, in pixels of the picture: its left and upper edge, width and height.
    fn rectangle(&mut self, object: DisplayObject<'gc>) -> [i32; 4] {
        let Some(bounds) = self.visible_bounds(object) else {
            return [0; 4];
        };
        let bounds = self.context().stage.view_matrix() * bounds;
        let edges = [bounds.x_min, bounds.y_min, bounds.width(), bounds.height()];
        edges.map(|edge| edge.to_pixels().round() as i32)
    }

    /// How many pixels of the picture an object covers.
    fn size(&mut self, object: DisplayObject<'gc>) -> u64 {
        let [_, _, width, height] = self.rectangle(object);
        width.max(0) as u64 * height.max(0) as u64
    }

    fn class_names(&self, object: DisplayObject<'gc>) -> Vec<String> {
        match object.object2() {
            Some(object) => self.class_chain(object.instance_class()),
            // Shapes on a timeline have no object unless a script asks for it
            None => vec![kind(object).into()],
        }
    }

    /// The names of a class and those that it extends, up to the first one that is part of Flash.
    fn class_chain(&self, class: Class<'gc>) -> Vec<String> {
        let mut names = Vec::new();
        for class in std::iter::successors(Some(class), |class| class.super_class()) {
            names.push(class.name().local_name().to_string());
            if self.is_built_in(class) {
                break;
            }
        }
        names
    }

    fn is_built_in(&self, class: Class<'gc>) -> bool {
        let globals = self.activation.context.avm2.playerglobals_domain();
        class
            .translation_unit()
            .is_none_or(|unit| unit.domain() == globals)
    }

    /// The text of a text field.
    fn own_text(&mut self, object: DisplayObject<'gc>) -> Option<String> {
        let text = match object {
            DisplayObject::EditText(field) => field.text(),
            DisplayObject::Text(text) => text.text(self.context())?,
            _ => return None,
        };
        Some(tidy(&text)).filter(|text| !text.is_empty())
    }

    /// Everything that can be read within an object.
    fn whole_text(&mut self, object: DisplayObject<'gc>) -> String {
        fn collect<'gc>(
            this: &mut Inspector<'_, 'gc>,
            object: DisplayObject<'gc>,
            texts: &mut Vec<String>,
        ) {
            if !object.visible() || texts.iter().map(String::len).sum::<usize>() > MAX_TEXT {
                return;
            }
            texts.extend(this.own_text(object));
            for child in this.children(object) {
                collect(this, child, texts);
            }
        }
        let mut texts = Vec::new();
        collect(self, object, &mut texts);
        shorten(texts.join(" "), MAX_TEXT)
    }

    /// Where the picture of a bitmap is from, which is an address or the name of a class.
    fn own_picture(&self, object: DisplayObject<'gc>) -> Option<String> {
        let data = object.as_bitmap()?.bitmap_data();
        if let Some(origin) = data.origin() {
            return Some(origin.to_string());
        }
        let classes = self.class_chain(data.object2()?.instance_class());
        (classes.len() > 1).then(|| classes[0].clone())
    }

    /// The objects that handle the events of this one, such as what a unit on a map stands for.
    fn owners(&mut self, object: DisplayObject<'gc>) -> Vec<Object<'gc>> {
        let mut owners: Vec<Object<'gc>> = Vec::new();
        for (_, handler) in self.handlers(object) {
            let receiver = handler.and_then(|receiver| receiver.as_object());
            let Some(receiver) = receiver.filter(|receiver| receiver.as_display_object().is_none())
            else {
                continue;
            };
            if !owners.iter().any(|owner| Object::ptr_eq(*owner, receiver)) {
                owners.push(receiver);
            }
        }
        owners
    }

    /// The events that something waits for, along with the object that the function belongs to.
    fn handlers(&mut self, object: DisplayObject<'gc>) -> Vec<(String, Option<Value<'gc>>)> {
        let object = object.object2().map(Object::from);
        object.map_or_else(Vec::new, |object| self.listeners(object))
    }

    /// The same for anything that has events, which doesn't have to be on the stage.
    fn listeners(&mut self, dispatcher: Object<'gc>) -> Vec<(String, Option<Value<'gc>>)> {
        let list = dispatcher.get_slot(dispatcher_slots::DISPATCH_LIST);
        let list = list.as_object();
        let Some(list) = list.and_then(|list| list.as_dispatch_object()) else {
            return Vec::new();
        };
        let list = list.dispatch();
        let handlers = list
            .iter(self.activation.gc())
            .map(|(event, handler)| (event.to_string(), handler.executable().bound_receiver()));
        handlers.collect()
    }

    /// What the movie waits for to happen to an object, such as `click`.
    fn events(&mut self, object: DisplayObject<'gc>) -> Vec<String> {
        let handlers = self.handlers(object).into_iter();
        let mut events: Vec<String> = handlers.map(|(event, _)| event).collect();
        events.sort();
        events.dedup();
        events
    }

    fn describe_element(
        &mut self,
        target: Option<DisplayObject<'gc>>,
        picture: Option<DisplayObject<'gc>>,
    ) -> Json {
        let is_picture = match (target, picture) {
            (Some(target), Some(picture)) => {
                let screen = self.context().renderer.viewport_dimensions();
                let screen = u64::from(screen.width) * u64::from(screen.height);
                let size = self.size(target);
                // It's the background of something else then, such as a window
                size > screen / 8 && self.size(picture) < size / 3
            }
            _ => target.is_none(),
        };
        let Some(object) = (if is_picture { picture } else { target }) else {
            return Json::Null;
        };
        let mut result = json!({
            "from": if is_picture { "picture" } else { "target" },
            "rect": self.rectangle(object),
            "label": self.whole_text(object),
        });
        if let Some(selected) = self.select(object, picture) {
            result["selector"] = Selector::from_path(selected.path).to_string().into();
            result["place"] = selected.place.into();
            result["number"] = selected.number.into();
            result["basis"] = selected.basis.into();
            result["level"] = selected.level.into();
        }
        result
    }

    /// Lists an object along with everything around it, from the inside to the outside.
    fn describe_place(&mut self, object: DisplayObject<'gc>) -> Json {
        let mut path = Vec::new();
        let size = self.size(object);
        let mut is_near = true;
        let ancestors = std::iter::successors(Some(object), |object| object.parent());
        for object in ancestors.take_while(|object| object.as_stage().is_none()) {
            let mut description = self.describe(object, true);
            // Then it's still about the same thing
            is_near = is_near && self.size(object) <= 3 * size;
            description["near"] = is_near.into();
            let conditions = self.possible_conditions(object);
            let conditions = conditions.iter().map(Condition::to_string);
            description["conditions"] = conditions.collect::<Vec<_>>().into();
            path.push(description);
        }
        path.into()
    }

    fn describe_found(&mut self, object: DisplayObject<'gc>, keys: &[&str], points: bool) -> Json {
        self.parts = 0;
        let mut result = self.describe(object, keys.contains(&"*"));
        result["rect"] = json!(self.rectangle(object));
        result["label"] = self.whole_text(object).into();
        if points && let Some(point) = self.click_point(object, false) {
            result["point"] = json!(point);
        }
        let keys = keys.iter().filter(|key| **key != "*");
        let values: Map<_, _> = keys
            .filter_map(|key| Some((key.to_string(), self.value_of(object, key)?)))
            .collect();
        if !values.is_empty() {
            result["values"] = values.into();
        }
        result
    }

    /// A place of the picture where a click gets to this object, or to what it's a part of. The middle comes
    /// first. For a direct click, keep looking past siblings and containers that are much larger. Otherwise,
    /// the object has to be what can be seen there. A click would also get to a container of everything if it's
    /// on something else in there that doesn't react.
    fn click_point(&mut self, object: DisplayObject<'gc>, direct: bool) -> Option<[f64; 2]> {
        const PLACES: [f64; 5] = [0.5, 0.3, 0.7, 0.1, 0.9];

        let bounds = self.visible_bounds(object)?;
        let stage = self.context().stage;
        let view = stage.view_matrix();
        let screen = self.context().renderer.viewport_dimensions();
        let screen = Rectangle {
            x_min: Twips::ZERO,
            x_max: Twips::from_pixels(screen.width.into()),
            y_min: Twips::ZERO,
            y_max: Twips::from_pixels(screen.height.into()),
        };
        for y in PLACES {
            for x in PLACES {
                let point = Point::new(
                    bounds.x_min + Twips::from_pixels(bounds.width().to_pixels() * x),
                    bounds.y_min + Twips::from_pixels(bounds.height().to_pixels() * y),
                );
                if !screen.contains(view * point) {
                    continue;
                }
                let Some(target) = self.pick(point) else {
                    continue;
                };
                let target = target.as_displayobject();
                let is_same = is_within(target, object)
                    || (is_within(object, target)
                        && (self.size(target) <= 3 * self.size(object)
                            || !direct && self.is_seen_at(object, point)))
                    || (!direct && same(target.parent(), object.parent()));
                if is_same {
                    let point = view * point;
                    return Some([point.x.to_pixels(), point.y.to_pixels()]);
                }
            }
        }
        None
    }

    /// Whether there's nothing else in front of an object at this place of the stage.
    fn is_seen_at(&mut self, object: DisplayObject<'gc>, point: Point<Twips>) -> bool {
        self.visible_at(self.stage(), point)
            .is_none_or(|seen| is_within(seen, object) || is_within(object, seen))
    }

    /// The object itself, without its parts.
    fn describe(&mut self, object: DisplayObject<'gc>, with_data: bool) -> Json {
        let mut result = Map::new();
        result.insert("class".into(), self.class_names(object).into());
        if let Some(name) = object.name() {
            let name = name.to_string();
            let key = if is_lasting_name(&name) {
                "name"
            } else {
                "changingName"
            };
            result.insert(key.into(), name.into());
        }
        if object.id() != 0 {
            let movie = object.movie();
            let file = movie.url().split(['?', '#']).next().unwrap_or_default();
            let file = file.rsplit('/').next().unwrap_or_default();
            result.insert("symbol".into(), json!([object.id(), file]));
        }
        if let Some(text) = self.own_text(object) {
            result.insert("text".into(), shorten(text, MAX_TEXT).into());
        }
        if let Some(picture) = self.own_picture(object) {
            result.insert("picture".into(), picture.into());
        }
        if let Some(clip) = object.as_movie_clip()
            && clip.header_frames() > 1
        {
            let label = clip.current_label().map(|(label, _)| label.to_string());
            result.insert(
                "frame".into(),
                json!([clip.current_frame(), clip.header_frames(), label]),
            );
        }
        if !object.visible() {
            result.insert("hidden".into(), true.into());
        }
        if object.alpha() != 1.0 {
            result.insert("alpha".into(), object.alpha().into());
        }
        if is_gray(object) {
            result.insert("gray".into(), true.into());
        }
        if let Some(interactive) = object.as_interactive()
            && !interactive.mouse_enabled()
        {
            result.insert("disabled".into(), true.into());
        }
        if is_button(object) {
            result.insert("buttonMode".into(), true.into());
        }
        let events = self.events(object);
        if !events.is_empty() {
            result.insert("events".into(), events.into());
        }
        let mut data = Vec::new();
        // The outermost objects belong to the whole movie, along with everything that it knows
        if with_data && !object.is_root() {
            if let Some(object) = object.object2() {
                let fields = self.fields(object.into(), MAX_DEPTH);
                if !fields.is_empty() {
                    data.push(Json::Object(fields));
                }
            }
            let mut owners = self.owners(object);
            // Something invisible is often there to be clicked in place of everything around it
            for part in self.children(object) {
                if part.visible() && part.alpha() <= 0.0 {
                    owners.extend(self.owners(part));
                }
            }
            let mut seen = FnvHashSet::default();
            owners.retain(|owner| seen.insert(owner.as_ptr()));
            for owner in owners {
                let mut fields = Map::new();
                let class = owner
                    .as_class_object()
                    .map(ClassObject::inner_class_definition);
                let classes = self.class_chain(class.unwrap_or_else(|| owner.instance_class()));
                fields.insert("$class".into(), classes.into());
                fields.extend(self.fields(owner, MAX_DEPTH));
                data.push(Json::Object(fields));
            }
        }
        if !data.is_empty() {
            result.insert("data".into(), data.into());
        }
        Json::Object(result)
    }

    /// What a script has added to an object, except for functions. For something like a point, that's all of it.
    fn fields(&mut self, object: Object<'gc>, depth: u32) -> Map<String, Json> {
        let built_in =
            std::iter::successors(Some(object.instance_class()), |class| class.super_class())
                .find(|class| self.is_built_in(*class));
        let first = built_in.map_or(0, |class| class.slot_count());
        let mut slots: Vec<(usize, AvmString<'gc>)> = object
            .vtable()
            .resolved_traits()
            .filter_map(|(name, namespace, property)| match property {
                Property::Slot { slot_id } | Property::ConstSlot { slot_id }
                    if slot_id >= first || namespace.is_public_unnamed() =>
                {
                    Some((slot_id, name))
                }
                _ => None,
            })
            .collect();
        slots.sort_by_key(|(slot_id, _)| *slot_id);

        let mut values: Vec<(String, Value<'gc>)> = Vec::new();
        for (slot_id, name) in slots {
            values.push((name.to_string(), object.get_slot(slot_id)));
        }
        for (key, property) in object.base().values().iter() {
            let key = match key {
                DynamicKey::String(key) => key.to_string(),
                DynamicKey::Uint(key) => key.to_string(),
                DynamicKey::Object(_) => continue,
            };
            values.push((key, property.value));
        }
        // Readable names tell more
        values.sort_by_key(|(name, _)| !is_readable(name) && name.parse::<u32>().is_err());

        let mut fields = Map::new();
        for (name, value) in values {
            if fields.len() >= MAX_PARTS || self.parts >= MAX_ALL_PARTS {
                fields.insert("$more".into(), true.into());
                break;
            }
            self.parts += 1;
            let is_function = value
                .as_object()
                .is_some_and(|v| v.as_function_object().is_some());
            if !is_function {
                let value = self.value(value, depth);
                fields.insert(name, value);
            }
        }
        fields
    }

    fn value(&mut self, value: Value<'gc>, depth: u32) -> Json {
        match value.normalize() {
            Value::Undefined | Value::Null => Json::Null,
            Value::Bool(value) => value.into(),
            Value::Integer(value) => value.into(),
            Value::Number(value) if value.is_finite() => value.into(),
            Value::Number(value) => value.to_string().into(),
            Value::String(value) => shorten(value.to_string(), MAX_TEXT).into(),
            Value::Object(value) => self.object(value, depth),
        }
    }

    fn object(&mut self, object: Object<'gc>, depth: u32) -> Json {
        if let Some(display_object) = object.as_display_object() {
            let mut text = format!("<{}", self.class_names(display_object).join(":"));
            if let Some(name) = display_object.name() {
                text += &format!(" #{name}");
            }
            return (text + ">").into();
        }
        if let Some(class) = object.as_class_object() {
            return format!(
                "<class {}>",
                class.inner_class_definition().name().local_name()
            )
            .into();
        }
        if let Some(date) = object.as_date_object() {
            return date.date_time().map(|date| date.to_rfc3339()).into();
        }
        if let Some(bytes) = object.as_bytearray() {
            return format!("<{} bytes>", bytes.len()).into();
        }
        if let Some(number) = self.boxed_number(object) {
            return number;
        }

        let elements: Option<(usize, Vec<Value<'gc>>)> =
            if let Some(array) = object.as_array_storage() {
                let first = (0..array.length().min(MAX_PARTS)).map(|i| array.get(i));
                Some((
                    array.length(),
                    first
                        .map(|value| value.unwrap_or(Value::Undefined))
                        .collect(),
                ))
            } else if let Some(vector) = object.as_vector_storage() {
                let first = vector.storage().iter().take(MAX_PARTS).copied();
                Some((vector.length(), first.collect()))
            } else {
                None
            };
        if let Some((length, elements)) = elements {
            return if depth == 0 {
                format!("<{length} elements>").into()
            } else {
                elements
                    .into_iter()
                    .map(|element| self.value(element, depth - 1))
                    .collect()
            };
        }

        let class = object.instance_class();
        let is_plain = class.is_builtin_object();
        if depth == 0 {
            return if is_plain {
                format!("<{} properties>", object.base().values().len()).into()
            } else {
                format!("<{}>", class.name().local_name()).into()
            };
        }
        let mut result = Map::new();
        if !is_plain {
            result.insert("$class".into(), self.class_chain(class).into());
        }
        result.extend(self.fields(object, depth - 1));
        Json::Object(result)
    }

    /// Some movies keep numbers in objects, such as countdowns, or to make it harder to change them. Those have
    /// a getter for the number.
    fn boxed_number(&mut self, object: Object<'gc>) -> Option<Json> {
        if self.is_built_in(object.instance_class()) {
            return None;
        }
        let vtable = object.vtable();
        let getter = vtable
            .resolved_traits()
            .find_map(|(name, _, property)| match property {
                Property::Virtual { get: Some(get), .. } if &*name == b"value" => Some(get),
                _ => None,
            })?;
        let method = vtable.get_full_method(getter)?.method;
        let result = method.return_type()?.local_name()?;
        if !["int", "uint", "Number"]
            .iter()
            .any(|name| &*result == name.as_bytes())
        {
            return None;
        }
        let object = Value::from(object);
        let number =
            object.call_method_with_args(getter, FunctionArgs::empty(), &mut self.activation);
        Some(self.value(number.ok()?, 0)).filter(Json::is_number)
    }

    /// Everything that fits, unless it's hidden, in the order that it's drawn.
    fn find_all(&mut self, selector: &Selector) -> Vec<DisplayObject<'gc>> {
        let stage = self.stage();
        if let [path] = selector.paths.as_slice() {
            return self.follow(stage, path);
        }
        let mut found = Vec::new();
        for path in &selector.paths {
            found.extend(self.follow(stage, path));
        }
        if found.len() > 1 {
            self.sort_by_place(&mut found);
            found.dedup_by_key(|object| object.as_ptr());
        }
        found
    }

    fn sort_by_place(&self, objects: &mut [DisplayObject<'gc>]) {
        // Usually only a few of the objects on the stage matched.
        let mut places = objects
            .iter()
            .map(|object| (object.as_ptr(), None))
            .collect();
        self.add_places(self.stage(), &mut places, &mut 0);
        objects.sort_by_key(|object| places[&object.as_ptr()]);
    }

    /// Everything that a path leads to from here.
    fn follow(&mut self, start: DisplayObject<'gc>, path: &Path) -> Vec<DisplayObject<'gc>> {
        let mut found = vec![start];
        for step in path {
            let several = found.len() > 1;
            let mut next = Vec::new();
            for object in found {
                match step.relation {
                    Relation::Within => self.add_fitting_parts(object, step, &mut next),
                    Relation::Child => self.add_fitting(self.children(object), step, &mut next),
                    Relation::Sibling | Relation::NextSibling => {
                        let siblings = object.parent().map(|parent| self.children(parent));
                        let siblings = siblings
                            .into_iter()
                            .flatten()
                            .filter(|other| other.visible());
                        let mut later = siblings
                            .skip_while(|other| !DisplayObject::ptr_eq(*other, object))
                            .skip(1)
                            .collect::<Vec<_>>();
                        if step.relation == Relation::NextSibling {
                            later.truncate(1);
                        }
                        self.add_fitting(later, step, &mut next);
                    }
                }
            }
            // There can be several ways to the same object
            if next.len() > 1 {
                let mut seen = FnvHashSet::default();
                next.retain(|object: &DisplayObject<'gc>| seen.insert(object.as_ptr()));
            }
            if let Some(place) = &step.place {
                // Children of several containers can be interleaved in the drawing.
                if several
                    && next.len() > 1
                    && matches!(
                        place,
                        Place::Left
                            | Place::Right
                            | Place::Top
                            | Place::Bottom
                            | Place::Min(_)
                            | Place::Max(_)
                    )
                {
                    self.sort_by_place(&mut next);
                }
                let chosen = self.at_place(&next, place);
                next.clear();
                next.extend(chosen);
            }
            found = next;
        }
        found
    }

    /// Chooses from the distinct objects that fit this step, in drawing order.
    fn at_place(
        &mut self,
        objects: &[DisplayObject<'gc>],
        place: &Place,
    ) -> Option<DisplayObject<'gc>> {
        match place {
            Place::Nth(nth) => objects.get(nth - 1).copied(),
            Place::Last => objects.last().copied(),
            Place::Unique => (objects.len() == 1).then(|| objects[0]),
            Place::Random if objects.len() < 2 => objects.first().copied(),
            Place::Random => {
                // Don't advance the movie's random number generator.
                let mut rng = SmallRng::try_from_rng(&mut SysRng).ok()?;
                objects.choose(&mut rng).copied()
            }
            Place::Left | Place::Right | Place::Top | Place::Bottom => {
                let horizontal = matches!(place, Place::Left | Place::Right);
                let largest = matches!(place, Place::Right | Place::Bottom);
                extreme(objects, largest, |object| {
                    let bounds = self.visible_bounds(object)?;
                    if bounds.x_min >= bounds.x_max || bounds.y_min >= bounds.y_max {
                        return None;
                    }
                    let (min, max) = if horizontal {
                        (bounds.x_min, bounds.x_max)
                    } else {
                        (bounds.y_min, bounds.y_max)
                    };
                    Some(f64::from(min.get()).midpoint(f64::from(max.get())))
                })
            }
            Place::Min(key) | Place::Max(key) => {
                extreme(objects, matches!(place, Place::Max(_)), |object| {
                    number_in(&self.value_of(object, key)?)
                })
            }
        }
    }

    fn add_fitting(
        &mut self,
        objects: impl IntoIterator<Item = DisplayObject<'gc>>,
        step: &Step,
        found: &mut Vec<DisplayObject<'gc>>,
    ) {
        for object in objects {
            if object.visible() && self.fits_all(object, &step.conditions) {
                found.push(object);
            }
        }
    }

    /// Looks at everything within the object.
    fn add_fitting_parts(
        &mut self,
        object: DisplayObject<'gc>,
        step: &Step,
        found: &mut Vec<DisplayObject<'gc>>,
    ) {
        for child in self.children(object) {
            if child.visible() {
                if self.fits_all(child, &step.conditions) {
                    found.push(child);
                }
                self.add_fitting_parts(child, step, found);
            }
        }
    }

    /// Notes the relative drawing order of the matches, leaving detached objects unnumbered.
    fn add_places(
        &self,
        object: DisplayObject<'gc>,
        places: &mut FnvHashMap<*const DisplayObjectPtr, Option<usize>>,
        next: &mut usize,
    ) {
        for child in self.children(object) {
            if let Some(place) = places.get_mut(&child.as_ptr()) {
                *place = Some(*next);
                *next += 1;
            }
            self.add_places(child, places, next);
        }
    }

    fn fits_all(&mut self, object: DisplayObject<'gc>, conditions: &[Condition]) -> bool {
        conditions
            .iter()
            .all(|condition| self.fits(object, condition))
    }

    fn fits(&mut self, object: DisplayObject<'gc>, condition: &Condition) -> bool {
        match condition {
            Condition::Any => true,
            Condition::Name(pattern) => {
                let name = object.name();
                name.is_some_and(|name| matches(pattern, &name.to_utf8_lossy()))
            }
            Condition::Class(pattern) => self
                .classes(object)
                .take_while(|class| !self.is_built_in(*class))
                .any(|class| matches(pattern, &class.name().local_name().to_utf8_lossy())),
            Condition::BuiltInClass(pattern) => {
                (object.object2().is_none() && matches(pattern, kind(object)))
                    || self
                        .classes(object)
                        .filter(|class| self.is_built_in(*class))
                        .any(|class| matches(pattern, &class.name().local_name().to_utf8_lossy()))
            }
            Condition::Value(key, comparison, expected) => {
                let value = self.value_of(object, key);
                value.is_some_and(|value| comparison.fits(&as_text(value), expected))
            }
            Condition::HasValue(key) => {
                let value = self.value_of(object, key);
                value.is_some_and(|value| !["", "0", "0.0", "false"].contains(&&*as_text(value)))
            }
            Condition::Has(selector) => {
                let mut paths = selector.paths.iter();
                paths.any(|path| !self.follow(object, path).is_empty())
            }
            Condition::Not(others) => !others.iter().any(|other| self.fits_all(object, other)),
            Condition::Clickable => self.click_point(object, false).is_some(),
            Condition::Direct => self.click_point(object, true).is_some(),
            Condition::Gray => is_gray(object),
        }
    }

    /// The class of an object and those that it extends.
    fn classes(&self, object: DisplayObject<'gc>) -> impl Iterator<Item = Class<'gc>> + use<'gc> {
        let class = object.object2().map(|object| object.instance_class());
        std::iter::successors(class, |class| class.super_class())
    }

    /// What a key in a selector stands for, unless there's no such value.
    fn value_of(&mut self, object: DisplayObject<'gc>, key: &str) -> Option<Json> {
        match key {
            "text" => return self.own_text(object).map(Json::from),
            "picture" => return self.own_picture(object).map(Json::from),
            "frame" => return Some(object.as_movie_clip()?.current_frame().into()),
            "label" => {
                let (label, _) = object.as_movie_clip()?.current_label()?;
                return Some(label.to_string().into());
            }
            "buttonMode" => return Some(object.as_movie_clip()?.forced_button_mode().into()),
            "mouseEnabled" => return Some(object.as_interactive()?.mouse_enabled().into()),
            "events" => return Some(self.events(object).join(" ").into()),
            _ => {}
        }
        let own = object.object2().map(Object::from);
        let sources = own
            .into_iter()
            .chain(self.owners(object))
            .collect::<Vec<_>>();
        sources.into_iter().find_map(|source| {
            let mut value = Value::from(source);
            for part in key.split('.') {
                value = self.part(value.as_object()?, part)?;
            }
            Some(self.value(value, 1)).filter(|value| !value.is_null())
        })
    }

    /// A field, an element that has this number, or the text of something on the stage.
    fn part(&mut self, object: Object<'gc>, name: &str) -> Option<Value<'gc>> {
        if let Some(array) = object.as_array_storage() {
            return array.get(name.parse().ok()?);
        }
        if let Some(vector) = object.as_vector_storage() {
            return vector.get_optional(name.parse().ok()?);
        }
        let field = self.field(object, name);
        if field.is_some() || name != "text" {
            return field;
        }
        let text = self.own_text(object.as_display_object()?)?;
        Some(AvmString::new_utf8(self.activation.gc(), text).into())
    }

    /// The value of a field, whatever namespace that is in.
    fn field(&mut self, object: Object<'gc>, name: &str) -> Option<Value<'gc>> {
        let vtable = object.vtable();
        let key = (object.instance_class().as_ptr(), name.to_string());
        let slot = *self.slots.entry(key).or_insert_with(|| {
            vtable
                .resolved_traits()
                .find_map(|(n, _, property)| match property {
                    Property::Slot { slot_id } | Property::ConstSlot { slot_id }
                        if *n == *WString::from_utf8(name) =>
                    {
                        Some(slot_id)
                    }
                    _ => None,
                })
        });
        if let Some(slot) = slot {
            return Some(object.get_slot(slot));
        }
        let name = AvmString::new_utf8(self.activation.gc(), name);
        object.get_dynamic_property(name)
    }

    /// Finds a way to select this object that works without names that change. `picture` is what can be seen of
    /// it at the place that was pointed at.
    fn select(
        &mut self,
        object: DisplayObject<'gc>,
        picture: Option<DisplayObject<'gc>>,
    ) -> Option<Selected> {
        let is_unique =
            |selected: &Option<Selected>| selected.as_ref().is_some_and(|s| s.number == 1);
        let own = self.lasting_conditions(object);
        let mut best = self.select_by(object, own.into_iter().map(|c| vec![c]), "own");
        if is_unique(&best) {
            return best;
        }

        // Movies often put things into containers, and only those have a name. Something a lot larger is about
        // other things as well.
        let size = self.size(object);
        let wrappers = std::iter::successors(object.parent(), |object| object.parent());
        for (i, wrapper) in wrappers.enumerate() {
            if wrapper.as_stage().is_some() || self.size(wrapper) > size + size / 2 {
                break;
            }
            let conditions = self
                .lasting_conditions(wrapper)
                .into_iter()
                .map(|c| vec![c]);
            let selected = self.select_by(wrapper, conditions, "wrapper");
            let selected = selected.map(|selected| Selected {
                level: i + 1,
                ..selected
            });
            if is_unique(&selected) {
                return selected;
            }
            best = best.or(selected);
        }

        // A button can consist of nothing but a picture or a text
        if let Some(picture) = picture.filter(|picture| is_within(*picture, object)) {
            let conditions = self
                .lasting_conditions(picture)
                .into_iter()
                .map(|c| vec![c]);
            let selected = self.select_by(picture, conditions, "contents");
            if is_unique(&selected) {
                return selected;
            }
            best = best.or(selected);
        }

        let kind = Condition::BuiltInClass(self.class_names(object).pop()?);
        let mut contents = Vec::new();
        for child in self.children(object).take(MAX_PARTS) {
            for condition in self.lasting_conditions(child) {
                let step = Step {
                    relation: Relation::Child,
                    ..vec![condition].into()
                };
                let contents_condition = Condition::Has(Selector::from_path(vec![step]));
                contents.push(vec![kind.clone(), contents_condition]);
            }
        }
        // It takes a while to try all of them
        contents.truncate(5);
        let selected = self.select_by(object, contents.into_iter(), "contents");
        if is_unique(&selected) {
            return selected;
        }
        best.or(selected)
            .or_else(|| self.select_by(object, std::iter::once(vec![kind]), "order"))
    }

    /// Selects an object by one of these alternatives, and by something around it if that isn't enough.
    fn select_by(
        &mut self,
        object: DisplayObject<'gc>,
        alternatives: impl Iterator<Item = Vec<Condition>>,
        basis: &'static str,
    ) -> Option<Selected> {
        let ancestors: Vec<_> = std::iter::successors(object.parent(), |object| object.parent())
            .take_while(|object| object.as_stage().is_none())
            .collect();
        let mut best: Option<Selected> = None;
        for conditions in alternatives {
            let step = Step::from(conditions);
            // What else there is like that
            let all = self.find_all(&Selector::from_path(vec![step.clone()]));
            // It's hidden otherwise
            let place = position(&all, object)?;
            let mut offer = |path, place, number| {
                if best.as_ref().is_none_or(|best| number < best.number) {
                    best = Some(Selected {
                        path,
                        number,
                        place,
                        basis,
                        level: 0,
                    });
                }
            };
            offer(vec![step.clone()], place, all.len());
            for ancestor in &ancestors {
                let inside: Vec<_> = all
                    .iter()
                    .copied()
                    .filter(|other| is_within(*other, *ancestor))
                    .collect();
                if inside.len() == all.len() {
                    // Everything further outside has all of them, too
                    break;
                }
                let place = position(&inside, object)?;
                let mut conditions = self.lasting_conditions(*ancestor);
                conditions.retain(|condition| {
                    matches!(condition, Condition::Name(_) | Condition::Class(_))
                });
                for condition in conditions {
                    // The ancestor may not be the only one like that
                    let path = vec![Step::from(vec![condition]), step.clone()];
                    let number = self.find_all(&Selector::from_path(path.clone())).len();
                    if number == inside.len() {
                        offer(path, place, number);
                    }
                }
            }
            if best.as_ref().is_some_and(|best| best.number == 1) {
                break;
            }
        }
        let mut best = best?;
        if best.number > 1
            && let Some(last) = best.path.last_mut()
        {
            last.place = Some(Place::Nth(best.place));
        }
        Some(best)
    }

    /// What a selector can ask for to find an object, apart from the movie's data about it.
    fn possible_conditions(&mut self, object: DisplayObject<'gc>) -> Vec<Condition> {
        let mut conditions = self.lasting_conditions(object);
        conditions.retain(|condition| {
            !matches!(condition, Condition::Value(key, ..) if key != "text" && key != "picture")
        });
        // The last one is part of Flash
        let mut classes = self.class_names(object);
        let built_in = classes.pop();
        for class in classes.into_iter().filter(|class| is_readable(class)) {
            let condition = Condition::Class(class);
            if !conditions.contains(&condition) {
                conditions.push(condition);
            }
        }
        conditions.extend(built_in.map(Condition::BuiltInClass));
        if let Some(text) = self.own_text(object)
            && !text.is_empty()
            && text.chars().count() <= MAX_LABEL
        {
            let condition = Condition::equals("text", text);
            if !conditions.contains(&condition) {
                conditions.push(condition);
            }
        }
        // The number of the frame isn't one of them. It changes along with the drawings, and doesn't tell what it's about.
        let has_frames = object
            .as_movie_clip()
            .is_some_and(|clip| clip.header_frames() > 1);
        if let Some(label) = self.value_of(object, "label").filter(|_| has_frames) {
            conditions.push(Condition::equals("label", as_text(label)));
        }
        if is_button(object) {
            conditions.push(Condition::HasValue("buttonMode".into()));
        }
        if self.events(object).iter().any(|event| event == "click") {
            let click = Condition::Value("events".into(), Comparison::Part, "click".into());
            conditions.push(click);
        }
        conditions
    }

    /// What's special about an object and will probably stay that way, beginning with the best.
    fn lasting_conditions(&mut self, object: DisplayObject<'gc>) -> Vec<Condition> {
        let mut conditions = Vec::new();
        let name = object.name().map(|name| name.to_string());
        conditions.extend(
            name.filter(|name| is_lasting_name(name))
                .map(Condition::Name),
        );

        // Whatever the movie knows about the object, it often has an ID that's readable, or at least a type
        let mut numbers = Vec::new();
        let own = object.object2().map(Object::from);
        for owner in own.into_iter().chain(self.owners(object)) {
            for name in ["_type", "type", "_id", "id"] {
                let Some(value) = self.field(owner, name) else {
                    continue;
                };
                match self.value(value, 0) {
                    Json::String(text) if is_readable(&text) && text.len() <= MAX_LABEL => {
                        conditions.push(Condition::equals(name, text));
                    }
                    number @ Json::Number(_) => {
                        numbers.push(Condition::equals(name, number.to_string()));
                    }
                    _ => {}
                }
            }
        }
        conditions.extend(numbers);

        let class = self
            .classes(object)
            .take_while(|class| !self.is_built_in(*class))
            .find(|class| is_lasting_class(*class));
        let class = class.map(|class| class.name().local_name().to_utf8_lossy().into_owned());
        conditions.extend(class.map(Condition::Class));

        let text = self.own_text(object).filter(|text| {
            text.chars().count() <= MAX_LABEL && text.chars().any(char::is_alphabetic)
        });
        conditions.extend(text.map(|text| Condition::equals("text", lasting_text(&text))));
        let picture = self.own_picture(object);
        let picture =
            picture.map(|picture| Condition::equals("picture", lasting_address(&picture)));
        conditions.extend(picture);
        conditions
    }
}

/// The part of these bounds that is left by an object's mask, if there is any.
fn through_mask(object: DisplayObject<'_>, bounds: Rectangle<Twips>) -> Option<Rectangle<Twips>> {
    let mask = object
        .masker()
        .map(|masker| masker.world_bounds(BoundsMode::Engine));
    let scroll_rect = object
        .has_scroll_rect()
        .then(|| object.world_bounds(BoundsMode::Engine));
    let mut bounds = bounds;
    for limit in mask.into_iter().chain(scroll_rect) {
        if !bounds.intersects(&limit) {
            return None;
        }
        bounds = Rectangle {
            x_min: bounds.x_min.max(limit.x_min),
            x_max: bounds.x_max.min(limit.x_max),
            y_min: bounds.y_min.max(limit.y_min),
            y_max: bounds.y_max.min(limit.y_max),
        };
    }
    Some(bounds)
}

/// Whether the movie has the mouse become a hand there. Many of them only do that as long as a click has an effect.
fn is_button(object: DisplayObject<'_>) -> bool {
    object
        .as_movie_clip()
        .is_some_and(|clip| clip.forced_button_mode())
}

/// Whether a filter on an object, or on something around it, takes its colors away.
fn is_gray(object: DisplayObject<'_>) -> bool {
    std::iter::successors(Some(object), |object| object.parent()).any(|object| {
        object.filters().iter().any(|filter| {
            let Filter::ColorMatrixFilter(filter) = filter else {
                return false;
            };
            // Red, green and blue become the same mix of all three
            let [red, green, blue] = [0, 5, 10].map(|row| &filter.matrix[row..row + 3]);
            let is_same = |row: &[f32]| red.iter().zip(row).all(|(a, b)| (a - b).abs() < 0.01);
            is_same(green) && is_same(blue)
        })
    })
}

/// The first object with the smallest or largest finite value.
fn extreme<T: Copy>(
    objects: &[T],
    largest: bool,
    mut value: impl FnMut(T) -> Option<f64>,
) -> Option<T> {
    let mut best = None;
    let mut least = f64::INFINITY;
    for &object in objects {
        let Some(number) = value(object) else {
            continue;
        };
        let score = if largest { -number } else { number };
        if score.is_finite() && score < least {
            least = score;
            best = Some(object);
        }
    }
    best
}

/// The number that a value stands for. In a text, that's the first one, such as 36 in `Lv36`.
fn number_in(value: &Json) -> Option<f64> {
    if value.is_number() {
        return value.as_f64();
    }
    let text = value.as_str()?.replace(',', "");
    let number = text.trim_start_matches(|c: char| !c.is_ascii_digit());
    let is_negative = text[..text.len() - number.len()].ends_with('-');
    let end = number.find(|c: char| !c.is_ascii_digit() && c != '.');
    let number: f64 = number[..end.unwrap_or(number.len())]
        .trim_end_matches('.')
        .parse()
        .ok()?;
    Some(if is_negative { -number } else { number })
}

/// How a selector sees a value.
fn as_text(value: Json) -> String {
    match value {
        Json::String(text) => text,
        value => value.to_string(),
    }
}

/// What an object without a class is called.
fn kind(object: DisplayObject<'_>) -> &'static str {
    match object {
        DisplayObject::Stage(_) => "Stage",
        DisplayObject::Bitmap(_) => "Bitmap",
        DisplayObject::Avm1Button(_) | DisplayObject::Avm2Button(_) => "SimpleButton",
        DisplayObject::EditText(_) => "TextField",
        DisplayObject::Graphic(_) => "Shape",
        DisplayObject::MorphShape(_) => "MorphShape",
        DisplayObject::MovieClip(_) => "MovieClip",
        DisplayObject::Text(_) => "StaticText",
        DisplayObject::Video(_) => "Video",
        DisplayObject::LoaderDisplay(_) => "Loader",
        DisplayObject::TextLine(_) => "TextLine",
    }
}

fn same<'gc>(a: Option<DisplayObject<'gc>>, b: Option<DisplayObject<'gc>>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if DisplayObject::ptr_eq(a, b))
}

/// Counts from one.
fn position<'gc>(objects: &[DisplayObject<'gc>], object: DisplayObject<'gc>) -> Option<usize> {
    let mut objects = objects.iter();
    Some(objects.position(|other| DisplayObject::ptr_eq(*other, object))? + 1)
}

/// Whether the first one is the second one or a part of it.
pub(crate) fn is_within<'gc>(object: DisplayObject<'gc>, container: DisplayObject<'gc>) -> bool {
    std::iter::successors(Some(object), |object| object.parent())
        .any(|object| DisplayObject::ptr_eq(object, container))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extremes_skip_missing_and_non_finite_values() {
        let values = [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
        ];
        for largest in [false, true] {
            assert_eq!(extreme(&values, largest, |value| value), None);
        }
        let values = [
            None,
            Some(-2.5),
            Some(0.0),
            Some(-2.5),
            Some(-0.0),
            Some(f64::INFINITY),
        ];
        let indices = [0, 1, 2, 3, 4, 5];
        assert_eq!(extreme(&indices, false, |i| values[i]), Some(1));
        assert_eq!(extreme(&indices, true, |i| values[i]), Some(2));
    }

    #[test]
    fn numbers_in_texts() {
        for (text, number) in [
            ("36", Some(36.0)),
            ("Lv36", Some(36.0)),
            ("等级 5/12", Some(5.0)),
            ("10,000,000", Some(10_000_000.0)),
            ("+2.5%", Some(2.5)),
            ("-7", Some(-7.0)),
            ("4.", Some(4.0)),
            ("none", None),
            ("", None),
        ] {
            assert_eq!(number_in(&text.into()), number, "{text}");
        }
        assert_eq!(number_in(&1.5.into()), Some(1.5));
        assert_eq!(number_in(&Json::Null), None);
    }

    #[test]
    fn names_that_last() {
        for name in ["bHero", "_mc", "tipCount_Txt", "instanceOf", "$a1"] {
            assert!(is_lasting_name(name), "{name}");
        }
        for name in ["_-4ku", "instance1234", "root1", "", "1a", "a b"] {
            assert!(!is_lasting_name(name), "{name}");
        }
    }

    #[test]
    fn texts_without_numbers() {
        for (text, expected) in [
            ("全部收取", "全部收取"),
            ("收取 32,760", "收取 *"),
            ("剩余免费次数：3/3", "剩余免费次数：*"),
            ("第12天（00:05:30）", "第*天（*）"),
        ] {
            assert_eq!(lasting_text(text), expected);
            assert!(matches(expected, text));
        }
    }

    #[test]
    fn addresses_without_versions() {
        for (address, expected) in [
            (
                "https://a.com/res/20120522/buildings/OilPump/top.1.png?v=3",
                "*/OilPump/top.1.png",
            ),
            (
                "https://a.com/res/Resource/button2026122301/task.swf",
                "*/button*/task.swf",
            ),
            (
                "https://a.com/res/icon/icon_2026122301.png",
                "*/icon/icon_*.png",
            ),
            ("level_stars_BMD", "level_stars_BMD"),
        ] {
            assert_eq!(lasting_address(address), expected);
            assert!(matches(expected, address.split('?').next().unwrap()));
        }
    }
}
