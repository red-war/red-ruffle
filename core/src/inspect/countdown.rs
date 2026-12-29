//! Has a movie wait less.
//!
//! The next version of a movie can have other names for everything in its code. But its texts stay the same, and
//! what it does with its numbers hardly changes. So a countdown is found by a text in the same function, such as
//! the key of a message, and by how that function counts.

use super::*;
use crate::avm2::Domain;
use crate::avm2::globals::slots::flash_utils_timer as timer_slots;
use crate::avm2::script::{AbcFile, TranslationUnit};
use memchr::memmem::Finder;
use std::rc::{Rc, Weak};
use swf::avm2::read::Reader;
use swf::avm2::types::{
    AbcFile as Code, Exception, Index, Method, Multiname, Op, Trait, TraitKind,
};
use swf::extensions::ReadSwfExt;

/// How many steps are left to the movie. With the last one, it does everything that belongs to the end.
const REST: i32 = 1;

/// The countdowns in functions that mention one of these texts, see [`Inspector::hurry`].
pub struct Countdowns {
    texts: Vec<String>,

    /// What there is in all code that was looked through so far, with the number of the text.
    known: Vec<(Weak<AbcFile>, Vec<(usize, Countdown)>)>,
    skipped: u32,
}

impl Countdowns {
    pub fn new(texts: Vec<String>) -> Self {
        Self {
            texts,
            known: Vec::new(),
            skipped: 0,
        }
    }

    /// The texts that there is a countdown for.
    pub fn found(&self) -> Vec<&str> {
        let is_found = |i| {
            let mut found = self.known.iter().flat_map(|(_, found)| found);
            found.any(|(text, _)| *text == i)
        };
        let texts = self.texts.iter().enumerate();
        texts
            .filter(|(i, _)| is_found(*i))
            .map(|(_, text)| text.as_str())
            .collect()
    }

    /// How many steps the movie didn't have to wait for so far.
    pub fn skipped(&self) -> u32 {
        self.skipped
    }
}

/// A name in the code. The same one can be there several times, with other places to look for it.
#[derive(Clone, Copy, Debug)]
struct Name {
    index: Index<Multiname>,
    text: u32,
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Countdown {
    class: u32,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// `--left; if (left == 0) …` with a static field. If that goes on with `if (answers >= 2) …`, it would be
    /// too early before there are as many.
    Field {
        left: Name,
        ready: Option<(Name, i32)>,
    },

    /// `length - timer.currentCount` with a static timer. The length belongs to the object that listens to it.
    Timer { length: Name, timer: Name },
}

/// What an instruction does, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Get(Name),
    Set(Name),
    Number(i32),
    Mention(u32),
    Decrement,
    Subtract,
    IsEqual,

    /// Whether the first number gets to the second one, or to as much more than that.
    Reaches(i32),
    Other,
}

impl<'gc> Inspector<'_, 'gc> {
    /// Leaves out all but the end of the countdowns that are running. For those that begin later, this has to be
    /// called again.
    pub fn hurry(&mut self, countdowns: &mut Countdowns) {
        countdowns.known.retain(|(abc, _)| abc.strong_count() > 0);
        for unit in self.units() {
            let abc = unit.abc();
            let is_same = |(other, _): &(Weak<AbcFile>, _)| other.as_ptr() == Rc::as_ptr(&abc);
            let i = countdowns.known.iter().position(is_same);
            let i = i.unwrap_or_else(|| {
                let found = find(&*abc, |range| unit.data(*range), &countdowns.texts);
                countdowns.known.push((Rc::downgrade(&abc), found));
                countdowns.known.len() - 1
            });
            for (_, countdown) in &countdowns.known[i].1 {
                countdowns.skipped += self.skip(unit, *countdown).unwrap_or(0);
            }
        }
    }

    /// The code of everything that's loaded.
    fn units(&mut self) -> Vec<TranslationUnit<'gc>> {
        let library = &self.context().library;
        let mut domains: Vec<Domain<'gc>> = Vec::new();
        for movie in library.known_movies() {
            let library = library.library_for_movie(movie);
            if let Some(domain) = library.and_then(|library| library.try_avm2_domain())
                && !domains.iter().any(|d| d.as_ptr() == domain.as_ptr())
            {
                domains.push(domain);
            }
        }
        let mut seen = FnvHashSet::default();
        let mut units = Vec::new();
        for domain in domains {
            for (_, _, script) in domain.defs().iter() {
                let unit = script.translation_unit();
                if seen.insert(std::ptr::from_ref(unit.abc_ref())) {
                    units.push(unit);
                }
            }
        }
        units
    }

    /// Returns how many steps that has saved, if it's running.
    fn skip(&mut self, unit: TranslationUnit<'gc>, countdown: Countdown) -> Option<u32> {
        let class = unit
            .load_class(countdown.class, &mut self.activation)
            .ok()?;
        // There's none until the movie uses the class for the first time
        let statics = Object::from(class.class_object()?);
        let (object, slot, left, end) = match countdown.kind {
            Kind::Field { left, ready } => {
                if let Some((ready, least)) = ready
                    && self.number(statics, unit, ready)?.1 < least
                {
                    return None;
                }
                let (slot, left) = self.number(statics, unit, left)?;
                (statics, slot, left, REST)
            }
            Kind::Timer { length, timer } => {
                let slot = self.slot(statics, unit, timer)?;
                let timer = statics.get_slot(slot).as_object()?;
                // It's only running if there's one of the player for it
                timer.as_timer()?.timer()?;
                let listeners = self.listeners(timer).into_iter();
                let listener = listeners
                    .filter_map(|(_, receiver)| receiver?.as_object())
                    .find(|receiver| receiver.instance_class() == class)?;
                let (_, length) = self.number(listener, unit, length)?;
                let slot = timer_slots::_CURRENT_COUNT;
                let count = as_number(timer.get_slot(slot))?;
                (timer, slot, length - count, length - REST)
            }
        };
        let skipped = u32::try_from(left - REST).ok().filter(|steps| *steps > 0)?;
        object
            .set_slot(slot, end.into(), &mut self.activation)
            .ok()?;
        Some(skipped)
    }

    /// A field with that name in the code, and the number in it.
    fn number(
        &mut self,
        object: Object<'gc>,
        unit: TranslationUnit<'gc>,
        name: Name,
    ) -> Option<(usize, i32)> {
        let slot = self.slot(object, unit, name)?;
        Some((slot, as_number(object.get_slot(slot))?))
    }

    fn slot(
        &mut self,
        object: Object<'gc>,
        unit: TranslationUnit<'gc>,
        name: Name,
    ) -> Option<usize> {
        let name = unit.pool_multiname_static(&mut self.activation, name.index);
        match object.vtable().get_trait(&*name.ok()?)? {
            Property::Slot { slot_id } => Some(slot_id),
            _ => None,
        }
    }
}

fn as_number(value: Value<'_>) -> Option<i32> {
    match value.normalize() {
        Value::Integer(value) => Some(value),
        Value::Number(value) => Some(value as i32),
        _ => None,
    }
}

/// `data` returns what's in the strings and functions of the code.
fn find<'a, D>(
    code: &'a Code<D>,
    data: impl Fn(&'a D) -> &'a [u8],
    texts: &[String],
) -> Vec<(usize, Countdown)> {
    let pool = &code.constant_pool;
    let string = |number: u32| pool.strings.get(number.checked_sub(1)? as usize).map(&data);
    let name = |index: Index<Multiname>| {
        let name = pool.multinames.get(index.0.checked_sub(1)? as usize)?;
        match name {
            Multiname::QName { name, .. } | Multiname::Multiname { name, .. } => Some(Name {
                index,
                text: name.0,
            }),
            _ => None,
        }
    };
    let action_of = |op: &Op| {
        Some(match op {
            Op::GetLex { index } | Op::GetProperty { index } => {
                name(*index).map_or(Action::Other, Action::Get)
            }
            Op::SetProperty { index } | Op::InitProperty { index } => {
                name(*index).map_or(Action::Other, Action::Set)
            }
            Op::PushByte { value } => Action::Number((*value as i8).into()),
            Op::PushShort { value } => Action::Number((*value).into()),
            Op::PushInt { value } => {
                let number = value
                    .0
                    .checked_sub(1)
                    .and_then(|i| pool.ints.get(i as usize));
                number.map_or(Action::Other, |number| Action::Number(*number))
            }
            Op::PushString { value } => Action::Mention(value.0),
            Op::Decrement | Op::DecrementI => Action::Decrement,
            Op::Subtract | Op::SubtractI => Action::Subtract,
            Op::IfEq { .. } | Op::IfNe { .. } | Op::Equals => Action::IsEqual,
            Op::IfGe { .. } | Op::IfNge { .. } | Op::IfLt { .. } | Op::IfNlt { .. } => {
                Action::Reaches(0)
            }
            Op::IfGt { .. } | Op::IfNgt { .. } | Op::IfLe { .. } | Op::IfNle { .. } => {
                Action::Reaches(1)
            }
            Op::GreaterEquals | Op::LessThan => Action::Reaches(0),
            Op::GreaterThan | Op::LessEquals => Action::Reaches(1),
            _ if only_moves(op) => return None,
            _ => Action::Other,
        })
    };

    let mut found = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        let numbers = 1..=pool.strings.len() as u32;
        for number in numbers.filter(|number| string(*number) == Some(text.as_bytes())) {
            let mention = mention(number);
            let mention = Finder::new(&mention);
            for body in &code.method_bodies {
                let instructions = data(&body.code);
                if mention.find(instructions).is_none() {
                    continue;
                }
                let actions = actions(instructions, &body.exceptions, action_of);
                // The same bytes can also be a part of something else
                if !actions.contains(&Action::Mention(number)) {
                    continue;
                }
                let is_count = |name: Name| string(name.text) == Some(b"currentCount");
                let kind = kind_of(&actions, is_count);
                if let (Some(class), Some(kind)) = (class_of(code, body.method), kind) {
                    found.push((i, Countdown { class, kind }));
                }
            }
        }
    }
    found
}

/// The instruction that pushes the string with this number.
fn mention(mut number: u32) -> Vec<u8> {
    let mut bytes = vec![0x2C];
    while number >= 0x80 {
        bytes.push(number as u8 | 0x80);
        number >>= 7;
    }
    bytes.push(number as u8);
    bytes
}

/// The class with that method. Functions within others don't have one.
fn class_of<D>(code: &Code<D>, wanted: Index<Method>) -> Option<u32> {
    let has_it = |traits: &[Trait]| {
        traits.iter().any(|part| match part.kind {
            TraitKind::Method { method, .. }
            | TraitKind::Getter { method, .. }
            | TraitKind::Setter { method, .. } => method == wanted,
            _ => false,
        })
    };
    let mut classes = code.classes.iter().zip(&code.instances);
    let place =
        classes.position(|(class, instance)| has_it(&class.traits) || has_it(&instance.traits));
    place.map(|i| i as u32)
}

/// Everything that a function can get to, in the order of its code. Some movies have other instructions in
/// between, which are only there to confuse those who want to read it.
fn actions(
    code: &[u8],
    exceptions: &[Exception],
    action_of: impl Fn(&Op) -> Option<Action>,
) -> Vec<Action> {
    let mut reached = BTreeMap::new();
    let mut starts = vec![0];
    starts.extend(exceptions.iter().map(|e| e.target_offset as usize));
    while let Some(start) = starts.pop() {
        let mut position = start;
        while position < code.len() && !reached.contains_key(&position) {
            let mut reader = Reader::new(&code[position..]);
            let Ok(op) = reader.read_op() else {
                break;
            };
            let end = position + reader.pos(&code[position..]);
            let mut jump = |from: usize, offset: i32| {
                starts.push(from.saturating_add_signed(offset as isize));
            };
            match &op {
                Op::IfEq { offset }
                | Op::IfFalse { offset }
                | Op::IfGe { offset }
                | Op::IfGt { offset }
                | Op::IfLe { offset }
                | Op::IfLt { offset }
                | Op::IfNe { offset }
                | Op::IfNge { offset }
                | Op::IfNgt { offset }
                | Op::IfNle { offset }
                | Op::IfNlt { offset }
                | Op::IfStrictEq { offset }
                | Op::IfStrictNe { offset }
                | Op::IfTrue { offset }
                | Op::Jump { offset } => jump(end, *offset),
                Op::LookupSwitch(switch) => {
                    jump(position, switch.default_offset);
                    for offset in &switch.case_offsets {
                        jump(position, *offset);
                    }
                }
                _ => {}
            }
            reached.insert(position, action_of(&op));
            if matches!(
                op,
                Op::Jump { .. }
                    | Op::LookupSwitch(_)
                    | Op::Throw
                    | Op::ReturnValue
                    | Op::ReturnVoid
            ) {
                break;
            }
            position = end;
        }
    }
    reached.into_values().flatten().collect()
}

/// Whether an instruction doesn't do anything with a value, or only decides where to go on.
fn only_moves(op: &Op) -> bool {
    matches!(
        op,
        Op::CoerceA
            | Op::CoerceD
            | Op::CoerceI
            | Op::CoerceU
            | Op::ConvertB
            | Op::ConvertD
            | Op::ConvertI
            | Op::ConvertU
            | Op::Debug { .. }
            | Op::DebugFile { .. }
            | Op::DebugLine { .. }
            | Op::Dup
            | Op::FindProperty { .. }
            | Op::FindPropStrict { .. }
            | Op::GetLocal { .. }
            | Op::GetScopeObject { .. }
            | Op::IfFalse { .. }
            | Op::IfTrue { .. }
            | Op::Jump { .. }
            | Op::Kill { .. }
            | Op::Label
            | Op::Nop
            | Op::Pop
            | Op::PopScope
            | Op::PushFalse
            | Op::PushScope
            | Op::PushTrue
            | Op::SetLocal { .. }
            | Op::Swap
    )
}

fn kind_of(actions: &[Action], is_count: impl Fn(Name) -> bool) -> Option<Kind> {
    use Action::*;

    (0..actions.len()).find_map(|i| match actions[i..] {
        [Get(length), Get(timer), Get(count), Subtract, ..] if is_count(count) => {
            Some(Kind::Timer { length, timer })
        }
        [Get(left), Decrement, Set(same), ref rest @ ..] if same == left => {
            let ready = match *rest {
                [
                    Get(same),
                    Number(0),
                    IsEqual,
                    Get(ready),
                    Number(least),
                    Reaches(more),
                    ..,
                ] if same == left => Some((ready, least + more)),
                _ => None,
            };
            Some(Kind::Field { left, ready })
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: u32) -> Name {
        Name {
            index: Index::new(text),
            text,
        }
    }

    #[test]
    fn instructions_that_are_never_reached_do_not_matter() {
        let action_of = |op: &Op| match op {
            Op::PushByte { value } => Some(Action::Number((*value).into())),
            Op::ReturnVoid => Some(Action::Other),
            _ => None,
        };
        // It jumps over two bytes that would take the next instruction for their own if they were read. The branch
        // that goes back has already been there.
        let code = [
            0x24, 1, 0x10, 2, 0, 0, 0x24, 0x25, 0x24, 2, 0x26, 0x12, 0xFA, 0xFF, 0xFF, 0x24, 3,
            0x47,
        ];
        let expected = [
            Action::Number(1),
            Action::Number(2),
            Action::Number(3),
            Action::Other,
        ];
        assert_eq!(actions(&code, &[], action_of), expected);
    }

    #[test]
    fn countdowns_are_known_by_how_they_count() {
        use Action::*;
        let (left, answers, length, timer, count) = (name(1), name(2), name(3), name(4), name(5));
        let kind_of = |actions: &[Action]| kind_of(actions, |name| name == count);

        let field = [
            Get(left),
            Decrement,
            Set(left),
            Get(left),
            Number(0),
            IsEqual,
        ];
        let with = |rest: &[Action]| kind_of(&[&[Other], &field[..], rest].concat());
        let expect = |ready| Some(Kind::Field { left, ready });
        assert_eq!(
            with(&[Get(answers), Number(2), Reaches(0)]),
            expect(Some((answers, 2)))
        );
        assert_eq!(
            with(&[Get(answers), Number(1), Reaches(1)]),
            expect(Some((answers, 2)))
        );
        assert_eq!(with(&[Other, Mention(7)]), expect(None));
        assert_eq!(kind_of(&[Get(left), Decrement, Set(answers)]), None);

        let pause = [Other, Get(length), Get(timer), Get(count), Subtract, Other];
        assert_eq!(kind_of(&pause), Some(Kind::Timer { length, timer }));
        assert_eq!(
            kind_of(&[Number(20), Get(timer), Get(count), Subtract]),
            None
        );
    }

    #[test]
    fn mentions_have_as_many_bytes_as_they_need() {
        assert_eq!(mention(5), [0x2C, 5]);
        assert_eq!(mention(300), [0x2C, 0xAC, 2]);
    }

    /// Tells whether a new version of a movie still has them: `MOVIES="a.swf;b.swf" TEXTS="x;y"`.
    #[test]
    #[ignore = "needs movies"]
    fn movies_have_countdowns() {
        let list = |name| {
            std::env::var(name)
                .unwrap()
                .split(';')
                .map(String::from)
                .collect()
        };
        let (movies, texts): (Vec<String>, Vec<String>) = (list("MOVIES"), list("TEXTS"));
        for path in movies {
            let data = std::fs::read(&path).unwrap();
            let movie = swf::decompress_swf(&data[..]).unwrap();
            let movie = swf::parse_swf(&movie).unwrap();
            let mut found = Vec::new();
            for tag in &movie.tags {
                if let swf::Tag::DoAbc2(swf::DoAbc2 { data, .. }) | swf::Tag::DoAbc(data) = tag {
                    let code = Reader::new(data).read().unwrap();
                    found.extend(find(&code, |data| data.as_slice(), &texts));
                }
            }
            for (i, text) in texts.iter().enumerate() {
                let found: Vec<_> = found.iter().filter(|(text, _)| *text == i).collect();
                println!("{path}: {text}: {found:?}");
                assert!(!found.is_empty());
            }
        }
    }
}
