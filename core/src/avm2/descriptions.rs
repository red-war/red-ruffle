//! Keeping what `describeType` returns
//!
//! Some libraries look at the type of each object that they write as text. For a list with thousands
//! of them, that takes seconds, and hundreds of megabytes that can't be collected before the script
//! is done. That's because there's a new tree of XML for each call, although it's always the same for
//! objects of the same class.
//!
//! So whoever asks for the same type many times while a single script runs gets the same XML from some
//! point on, unless somebody has changed it.

use crate::avm2::class::Class;
use crate::avm2::e4x::E4XNode;
use crate::avm2::object::XmlObject;

use fnv::FnvHashMap;
use gc_arena::{Collect, Mutation};
use web_time::Instant;

/// How many times to make a new description for the same type first.
const MIN_REQUESTS: u32 = 8;

/// What a description is about.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Collect)]
#[collect(no_drop)]
pub struct Subject<'gc> {
    pub class: Class<'gc>,

    /// Whether it's about the class itself instead of an instance.
    pub is_static: bool,

    pub flags: u32,
}

#[derive(Default, Collect)]
#[collect(no_drop)]
struct Description<'gc> {
    requests: u32,

    /// The one that everybody gets, along with a copy of how it was in the beginning.
    shared: Option<(XmlObject<'gc>, E4XNode<'gc>)>,
}

#[derive(Default, Collect)]
#[collect(no_drop)]
pub struct Descriptions<'gc> {
    by_subject: FnvHashMap<Subject<'gc>, Description<'gc>>,

    /// The start of the script that these are for.
    #[collect(require_static)]
    script_start: Option<Instant>,
}

impl<'gc> Descriptions<'gc> {
    /// Returns the description to be used for the subject. Otherwise, there has to be a new one, which
    /// then has to be passed to `keep`.
    pub fn request(
        &mut self,
        subject: Subject<'gc>,
        script_start: Instant,
    ) -> Option<XmlObject<'gc>> {
        if self.script_start != Some(script_start) {
            self.by_subject.clear();
            self.script_start = Some(script_start);
        }

        let description = self.by_subject.entry(subject).or_default();
        description.requests = description.requests.saturating_add(1);
        let shared = description.shared.take();
        description.shared = shared.filter(|(xml, copy)| xml.node().is_unchanged_since(*copy));
        description.shared.map(|(xml, _)| xml)
    }

    pub fn keep(&mut self, subject: Subject<'gc>, xml: XmlObject<'gc>, mc: &Mutation<'gc>) {
        if let Some(description) = self.by_subject.get_mut(&subject)
            && description.requests >= MIN_REQUESTS
        {
            description.shared = Some((xml, xml.node().deep_copy(mc)));
        }
    }
}
