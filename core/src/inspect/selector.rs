//! A small language to select something on the stage, similar to the selectors of CSS.
//!
//! A selector for a single object consists of one or more of these, without spaces in between:
//!
//! - `#name` is for an instance with this name. `#item*` is for all with a name that begins like that.
//! - `.Class` is for an object of this class, or of one that extends it.
//! - `TextField` is the same for classes that are part of Flash, and `*` is for anything.
//! - `[key=value]` is for an object with this value, see below.
//! - `:has(…)` is for an object that has something else in it, `:not(…)` for one that isn't like that.
//! - `:clickable` is for an object that a click would get to, even by way of a sibling. `:direct` only
//!   allows the object itself, its parts, or a container of about the same size.
//! - `:gray` is for an object without its colors, like what can't be used at the moment often looks.
//! - `:nth(2)` is for the second one of those that fit otherwise. There's also `:first` and `:last`.
//! - `:unique` is for the only one, if there is just one. `:random` picks any one of them.
//! - `:left`, `:right`, `:top` and `:bottom` go by the middle of what can be seen of each object.
//! - `:min(key)` and `:max(key)` go by the smallest or largest finite number. In a text, that's the first one.
//!   Ties go to the one drawn first.
//!
//! `a b` is for a `b` anywhere within an `a`, and `a > b` for one that's directly in it. `a ~ b` is for a
//! `b` that comes after an `a` in the same container, and `a + b` for one that does so immediately. `a, b`
//! is for both of them.
//!
//! The key is `text` or `picture` for what an object itself shows, or `frame` or `label` for how far a
//! movie clip is. The number of a frame can change with each new drawing, so anything else that tells the
//! same is better. `buttonMode` is for whether the mouse becomes a hand there, `mouseEnabled` for whether
//! it takes clicks, and `events` for what the movie waits for, such as `click mouseOver`. These are parts
//! of Flash. Everything else is the name of a field in the data that the movie has about the object, where
//! `a.b` is a field within another one, and `a.text` is what can be read in the object that is the value
//! of a field. Values can be compared with `=`, `!=`, `^=` for how they
//! begin, `$=` for how they end, `*=` for what they contain, and `<`, `<=`, `>` or `>=` if they are numbers.
//! In a value after `=`, `*` stands for anything. `[key]` alone is for anything but nothing, 0 and false.

use std::fmt;
use std::str::FromStr;

/// Limit the input in bytes, the nesting of `:has` and `:not` together, and the number of conditions
/// and places across all paths, including those within other conditions.
const MAX_LENGTH: usize = 4096;
const MAX_NESTING: usize = 8;
const MAX_TERMS: usize = 128;

/// Any of the paths can lead to an object.
#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    pub(super) paths: Vec<Path>,
}

pub(super) type Path = Vec<Step>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Step {
    /// What this has to do with the step before, or with where the search begins.
    pub relation: Relation,
    pub conditions: Vec<Condition>,
    pub place: Option<Place>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Relation {
    #[default]
    Within,
    Child,
    Sibling,
    NextSibling,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Place {
    /// Counts from one.
    Nth(usize),
    Last,
    Unique,
    Random,
    Left,
    Right,
    Top,
    Bottom,
    Min(String),
    Max(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Condition {
    Any,
    Name(String),
    Class(String),
    BuiltInClass(String),
    Value(String, Comparison, String),
    HasValue(String),
    Has(Selector),
    Not(Vec<Vec<Condition>>),
    Clickable,
    Direct,
    Gray,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Comparison {
    Equal,
    Different,
    Start,
    End,
    Part,
    Less,
    AtMost,
    More,
    AtLeast,
}

/// The longer ones come first.
const COMPARISONS: [(&str, Comparison); 9] = [
    ("!=", Comparison::Different),
    ("^=", Comparison::Start),
    ("$=", Comparison::End),
    ("*=", Comparison::Part),
    ("<=", Comparison::AtMost),
    (">=", Comparison::AtLeast),
    ("=", Comparison::Equal),
    ("<", Comparison::Less),
    (">", Comparison::More),
];

impl Comparison {
    /// Compares a value to the one in the selector.
    pub fn fits(self, value: &str, expected: &str) -> bool {
        let numbers = || Some((value.parse::<f64>().ok()?, expected.parse::<f64>().ok()?));
        match self {
            Self::Equal => {
                matches(expected, value)
                    || numbers().is_some_and(|(value, expected)| value == expected)
            }
            Self::Different => !Self::Equal.fits(value, expected),
            Self::Start => value.starts_with(expected),
            Self::End => value.ends_with(expected),
            Self::Part => value.contains(expected),
            Self::Less => numbers().is_some_and(|(value, expected)| value < expected),
            Self::AtMost => numbers().is_some_and(|(value, expected)| value <= expected),
            Self::More => numbers().is_some_and(|(value, expected)| value > expected),
            Self::AtLeast => numbers().is_some_and(|(value, expected)| value >= expected),
        }
    }
}

/// Compares a text to a pattern, in which `*` stands for anything.
pub(super) fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    true
}

impl Condition {
    pub fn equals(key: &str, value: impl Into<String>) -> Self {
        Self::Value(key.into(), Comparison::Equal, value.into())
    }
}

impl Selector {
    pub(super) fn from_path(path: Path) -> Self {
        Self { paths: vec![path] }
    }
}

impl From<Vec<Condition>> for Step {
    fn from(conditions: Vec<Condition>) -> Self {
        Self {
            conditions,
            ..Default::default()
        }
    }
}

fn is_name_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || c == '*'
}

fn is_key_part(c: char) -> bool {
    c != '*' && (is_name_part(c) || c == '.')
}

/// Writes all of them with something in between.
fn write_list<T>(
    f: &mut fmt::Formatter<'_>,
    list: &[T],
    separator: &str,
    write: impl Fn(&mut fmt::Formatter<'_>, &T) -> fmt::Result,
) -> fmt::Result {
    for (i, item) in list.iter().enumerate() {
        if i > 0 {
            f.write_str(separator)?;
        }
        write(f, item)?;
    }
    Ok(())
}

impl fmt::Display for Condition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Any => f.write_str("*"),
            Self::Name(name) => write!(f, "#{name}"),
            Self::Class(name) => write!(f, ".{name}"),
            Self::BuiltInClass(name) => f.write_str(name),
            Self::Value(key, comparison, value) => {
                let mut signs = COMPARISONS.iter().filter(|(_, other)| other == comparison);
                let (sign, _) = signs.next().expect("the list is complete");
                let is_simple = |c: char| is_name_part(c) || "-./:%+".contains(c);
                if !value.is_empty() && value.chars().all(is_simple) {
                    write!(f, "[{key}{sign}{value}]")
                } else {
                    let value = value.replace('\\', "\\\\").replace('"', "\\\"");
                    write!(f, "[{key}{sign}\"{value}\"]")
                }
            }
            Self::HasValue(key) => write!(f, "[{key}]"),
            Self::Has(selector) => write!(f, ":has({selector})"),
            Self::Not(others) => {
                f.write_str(":not(")?;
                write_list(f, others, ", ", |f, conditions| {
                    write_list(f, conditions, "", |f, condition| write!(f, "{condition}"))
                })?;
                f.write_str(")")
            }
            Self::Clickable => f.write_str(":clickable"),
            Self::Direct => f.write_str(":direct"),
            Self::Gray => f.write_str(":gray"),
        }
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nth(nth) => write!(f, ":nth({nth})"),
            Self::Last => f.write_str(":last"),
            Self::Unique => f.write_str(":unique"),
            Self::Random => f.write_str(":random"),
            Self::Left => f.write_str(":left"),
            Self::Right => f.write_str(":right"),
            Self::Top => f.write_str(":top"),
            Self::Bottom => f.write_str(":bottom"),
            Self::Min(key) => write!(f, ":min({key})"),
            Self::Max(key) => write!(f, ":max({key})"),
        }
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_list(f, &self.paths, ", ", |f, path| {
            for (i, step) in path.iter().enumerate() {
                let (sign, space) = match step.relation {
                    Relation::Within => ("", ""),
                    Relation::Child => (">", " "),
                    Relation::Sibling => ("~", " "),
                    Relation::NextSibling => ("+", " "),
                };
                write!(f, "{}{sign}{space}", if i > 0 { " " } else { "" })?;
                write_list(f, &step.conditions, "", |f, condition| {
                    write!(f, "{condition}")
                })?;
                if let Some(place) = &step.place {
                    write!(f, "{place}")?;
                }
            }
            Ok(())
        })
    }
}

/// Something in a selector can't be understood.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectorError {
    /// Everything from the mistake on, up to the length limit. Nothing if the selector isn't complete.
    pub rest: String,
}

impl fmt::Display for SelectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.rest.is_empty() {
            f.write_str("the selector isn't complete")
        } else {
            write!(
                f,
                "the selector can't be understood from `{}` on",
                self.rest
            )
        }
    }
}

impl std::error::Error for SelectorError {}

impl FromStr for Selector {
    type Err = SelectorError;

    fn from_str(text: &str) -> Result<Self, SelectorError> {
        if text.len() > MAX_LENGTH {
            return Err(SelectorError {
                rest: text[..text.floor_char_boundary(MAX_LENGTH)].into(),
            });
        }
        let mut parser = Parser {
            rest: text,
            remaining: MAX_TERMS,
        };
        let selector = parser.selector(0);
        selector
            .filter(|_| parser.rest.is_empty())
            .ok_or_else(|| SelectorError {
                rest: parser.rest.into(),
            })
    }
}

/// Its functions return nothing if something else is missing at the current place.
struct Parser<'a> {
    rest: &'a str,
    remaining: usize,
}

impl<'a> Parser<'a> {
    fn take(&mut self, text: &str) -> Option<()> {
        self.rest = self.rest.strip_prefix(text)?;
        Some(())
    }

    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    /// Takes everything up to the first character that isn't a part of it.
    fn take_while(&mut self, is_part: impl Fn(char) -> bool) -> Option<&'a str> {
        let end = self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len());
        let (text, rest) = self.rest.split_at(end);
        if text.is_empty() {
            return None;
        }
        self.rest = rest;
        Some(text)
    }

    /// Within brackets, a selector can begin with a relation.
    fn selector(&mut self, depth: usize) -> Option<Selector> {
        let mut paths = Vec::new();
        loop {
            paths.push(self.path(depth)?);
            self.skip_space();
            if self.take(",").is_none() {
                return Some(Selector { paths });
            }
        }
    }

    fn path(&mut self, depth: usize) -> Option<Path> {
        let mut path = Vec::new();
        self.skip_space();
        let mut relation = Relation::default();
        if depth > 0 {
            relation = self.relation().unwrap_or_default();
        }
        loop {
            let (conditions, place) = self.conditions(depth)?;
            path.push(Step {
                relation,
                conditions,
                place,
            });
            let has_space = self.rest.starts_with(char::is_whitespace);
            self.skip_space();
            relation = match self.relation() {
                Some(relation) => relation,
                None if has_space
                    && !self.rest.is_empty()
                    && !self.rest.starts_with([',', ')']) =>
                {
                    Relation::Within
                }
                None => return Some(path),
            };
        }
    }

    fn relation(&mut self) -> Option<Relation> {
        let relation = match self.rest.chars().next()? {
            '>' => Relation::Child,
            '~' => Relation::Sibling,
            '+' => Relation::NextSibling,
            _ => return None,
        };
        self.rest = self.rest[1..].trim_start();
        Some(relation)
    }

    /// Everything about a single object.
    fn conditions(&mut self, depth: usize) -> Option<(Vec<Condition>, Option<Place>)> {
        if depth > MAX_NESTING {
            return None;
        }
        let mut conditions = Vec::new();
        let mut place = None;
        if let Some(name) = self.take_while(is_name_part) {
            self.remaining = self.remaining.checked_sub(1)?;
            conditions.push(match name {
                "*" => Condition::Any,
                _ => Condition::BuiltInClass(name.into()),
            });
        }
        while self.rest.starts_with(['#', '.', '[', ':']) {
            self.remaining = self.remaining.checked_sub(1)?;
            let condition = if self.take("#").is_some() {
                Condition::Name(self.take_while(is_name_part)?.into())
            } else if self.take(".").is_some() {
                Condition::Class(self.take_while(is_name_part)?.into())
            } else if self.take("[").is_some() {
                self.value()?
            } else {
                let start = self.rest;
                self.take(":")?;
                match self.take_while(is_name_part)? {
                    "has" => {
                        self.take("(")?;
                        let selector = self.selector(depth + 1)?;
                        self.take(")")?;
                        Condition::Has(selector)
                    }
                    "not" => Condition::Not(self.others(depth + 1)?),
                    "clickable" => Condition::Clickable,
                    "direct" => Condition::Direct,
                    "gray" => Condition::Gray,
                    name => {
                        place = Some(match name {
                            "first" => Place::Nth(1),
                            "last" => Place::Last,
                            "unique" => Place::Unique,
                            "random" => Place::Random,
                            "left" => Place::Left,
                            "right" => Place::Right,
                            "top" => Place::Top,
                            "bottom" => Place::Bottom,
                            "min" => Place::Min(self.key_argument()?),
                            "max" => Place::Max(self.key_argument()?),
                            "nth" => {
                                self.take("(")?;
                                let nth = self.take_while(|c| c.is_ascii_digit())?.parse().ok();
                                self.take(")")?;
                                Place::Nth(nth.filter(|nth| *nth > 0)?)
                            }
                            _ => {
                                self.rest = start;
                                return None;
                            }
                        });
                        // It applies to what fits everything else
                        break;
                    }
                }
            };
            conditions.push(condition);
        }
        if conditions.is_empty() {
            place.as_ref()?;
            conditions.push(Condition::Any);
        }
        Some((conditions, place))
    }

    /// What `:not` is for: one or more descriptions of a single object.
    fn others(&mut self, depth: usize) -> Option<Vec<Vec<Condition>>> {
        self.take("(")?;
        let mut others = Vec::new();
        loop {
            self.skip_space();
            let start = self.rest;
            let (conditions, place) = self.conditions(depth)?;
            if place.is_some() {
                self.rest = start;
                return None;
            }
            others.push(conditions);
            self.skip_space();
            if self.take(",").is_none() {
                self.take(")")?;
                return Some(others);
            }
        }
    }

    /// The key in `:min(key)` or `:max(key)`.
    fn key_argument(&mut self) -> Option<String> {
        self.take("(")?;
        self.skip_space();
        let key = self.take_while(is_key_part)?;
        if key.split('.').any(str::is_empty) {
            return None;
        }
        self.skip_space();
        self.take(")")?;
        Some(key.into())
    }

    /// The part of `[key=value]` after the first bracket.
    fn value(&mut self) -> Option<Condition> {
        self.skip_space();
        // `*` and `$` can be a part of the comparison
        let start = self.rest;
        let mut key = self.take_while(is_key_part)?;
        if self.rest.starts_with('=') && key.ends_with('$') {
            key = &key[..key.len() - 1];
            self.rest = &start[key.len()..];
        }
        if key.is_empty() {
            return None;
        }
        let key = key.to_string();
        self.skip_space();
        if self.take("]").is_some() {
            return Some(Condition::HasValue(key));
        }
        let (sign, comparison) = COMPARISONS
            .iter()
            .find(|(sign, _)| self.rest.starts_with(sign))?;
        self.take(sign)?;
        self.skip_space();
        let quote = self.rest.chars().next().filter(|c| matches!(c, '"' | '\''));
        let value = if let Some(quote) = quote {
            self.rest = &self.rest[1..];
            self.quoted(quote)?
        } else {
            self.take_while(|c| c != ']')?.trim_end().to_string()
        };
        self.skip_space();
        self.take("]")?;
        Some(Condition::Value(key, *comparison, value))
    }

    /// A text up to this quote. A backslash makes a quote a part of the text.
    fn quoted(&mut self, quote: char) -> Option<String> {
        let mut text = String::new();
        let mut chars = self.rest.char_indices();
        while let Some((i, c)) = chars.next() {
            if c == quote {
                self.rest = &self.rest[i + 1..];
                return Some(text);
            }
            text.push(if c == '\\' { chars.next()?.1 } else { c });
        }
        self.rest = "";
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stay_the_same() {
        for text in [
            "#bHero",
            "#taskItem*",
            ".WeaponCenterPanel #search0 [text=免费]",
            "#list .TaskItem:nth(3) #btn[_type=2]",
            "[text=\"领取 (1/3)\"]",
            "[text=\"a \\\"b\\\" ]\"] #c",
            "[picture=*/OilPump/top.1.png]",
            "[_buildingProps.type=resource][_stored>0]:clickable",
            "[_lvl>=5][_lvl<=9][a!=1][b^=x][c$=y][d*=z][e<-1.5]",
            "TextField[text]",
            "#box[buttonMode][events*=click]",
            "#a > .B ~ TextField + *",
            ".DailyTaskItem:has([text*=石油金属]) #go, #other",
            ".Item:has(> #check):not(.Old, #hidden[id=0]):last",
            "SimpleButton:gray:nth(2)",
            "#foo:clickable:unique",
            ".Unit:direct:gray:min(_lvl)",
            ".Unit:not(:direct):max(data.level)",
            "#a:random > .Item:direct",
            "#a:left, #b:right, .C:top, .D:bottom",
            "Sprite:has(> [_type]:max(data.stored.1))",
        ] {
            assert_eq!(text.parse::<Selector>().unwrap().to_string(), text);
        }
    }

    #[test]
    fn can_be_written_differently() {
        for (text, expected) in [
            ("  #a   #b ", "#a #b"),
            ("#a>#b+#c~#d", "#a > #b + #c ~ #d"),
            ("#a,#b", "#a, #b"),
            ("[ text = 'it\\'s' ]", "[text=\"it's\"]"),
            ("[text=免费 领取]", "[text=\"免费 领取\"]"),
            (":first", "*:nth(1)"),
            ("#a :last", "#a *:last"),
            (":unique", "*:unique"),
            ("#a :max( data.level )", "#a *:max(data.level)"),
        ] {
            assert_eq!(text.parse::<Selector>().unwrap().to_string(), expected);
        }
    }

    #[test]
    fn comparisons_have_signs() {
        for (sign, comparison) in COMPARISONS {
            let selector = format!("[a.b{sign}c]").parse::<Selector>().unwrap();
            let expected = Condition::Value("a.b".into(), comparison, "c".into());
            assert_eq!(selector.paths[0][0].conditions, [expected], "{sign}");
        }
    }

    #[test]
    fn mistakes() {
        for text in [
            "",
            "#",
            "#a >",
            "> #a",
            "#a,",
            "#a >> #b",
            "[text",
            "[text=",
            "[text=]",
            "[text=\"a]",
            "[text=\"a\"b]",
            "[=a]",
            "[$=a]",
            "#a:nth(0)",
            "#a:nth(x)",
            "#a:unknown",
            "#a:first#b",
            "#a:unique:random",
            "#a:left:direct",
            "#a:min",
            "#a:min()",
            "#a:max( )",
            "#a:min(a..b)",
            "#a:max(.level)",
            "#a:max(data.)",
            "#a:max(data.*)",
            "#a:min(a=b)",
            "#a:min(a b)",
            "#a:has()",
            "#a:not(#b #c)",
            "#a:not(:first)",
            "#a:not(:direct:top)",
            "#a)",
        ] {
            assert!(text.parse::<Selector>().is_err(), "{text}");
        }
    }

    #[test]
    fn limits_apply_to_the_whole_selector() {
        for opening in [":has(", ":not("] {
            let nested = format!(
                "{}*{}",
                opening.repeat(MAX_NESTING),
                ")".repeat(MAX_NESTING)
            );
            assert!(nested.parse::<Selector>().is_ok());
            assert!(format!(":has({nested})").parse::<Selector>().is_err());
            assert!(format!(":not({nested})").parse::<Selector>().is_err());
        }
        let many = "#a".repeat(MAX_TERMS);
        assert!(many.parse::<Selector>().is_ok());
        for text in [
            format!("{many}:unique"),
            format!("{many}, *"),
            format!(":has({many})"),
        ] {
            assert!(text.parse::<Selector>().is_err());
        }
        let name = "a".repeat(MAX_LENGTH - 2);
        assert!(format!("#{name}x").parse::<Selector>().is_ok());
        assert!(format!("#{name}字").parse::<Selector>().is_err());
        assert!(":has(".repeat(100_000).parse::<Selector>().is_err());
    }

    #[test]
    fn mistakes_have_a_place() {
        for (text, rest) in [("#a:unknown", ":unknown"), ("#a >", ""), ("#a ]b", "]b")] {
            assert_eq!(text.parse::<Selector>().unwrap_err().rest, rest);
        }
    }

    #[test]
    fn patterns() {
        assert!(matches("免费", "免费"));
        assert!(!matches("免费", "免费 1"));
        assert!(matches("免费*", "免费 1"));
        assert!(matches("*费*", "免费 1"));
        assert!(!matches("*费", "免费 1"));
        assert!(matches("a*b*c", "a-b-b-c"));
        assert!(!matches("a*b*c", "a-c-b"));
        assert!(!matches("ab*ba", "aba"));
        assert!(matches("*", ""));
    }

    #[test]
    fn comparisons() {
        assert!(Comparison::Equal.fits("5.0", "5"));
        assert!(Comparison::Different.fits("5", "6"));
        assert!(Comparison::Start.fits("免费领取", "免费"));
        assert!(Comparison::End.fits("a/b.png", "/b.png"));
        assert!(Comparison::Part.fits("收集3次石油金属", "石油"));
        assert!(Comparison::Less.fits("9", "10"));
        assert!(Comparison::AtMost.fits("10", "10"));
        assert!(Comparison::More.fits("10", "9"));
        assert!(Comparison::AtLeast.fits("-1", "-1.5"));
        assert!(!Comparison::More.fits("abc", "1"));
    }
}
