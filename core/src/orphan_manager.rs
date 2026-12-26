//! Special handling for AVM2 orphan objects

use crate::context::UpdateContext;
use crate::display_object::{DisplayObject, DisplayObjectWeak, TDisplayObject};
use gc_arena::{Collect, Mutation};
use std::rc::Rc;

/// The list of 'orphan' objects - these objects have no parent,
/// so we need to manually run their frames in `run_all_phases_avm2` to match
/// Flash's behavior. Clips are added to this list with `add_orphan_movie`.
/// and are removed automatically by `cleanup_dead_orphans`.
///
/// We store `DisplayObjectWeak`, since we don't want to keep these objects
/// alive if they would otherwise be garbage-collected. The movie will
/// stop ticking whenever garbage collection runs if there are no more
/// strong references around (this matches Flash's behavior).
#[derive(Collect)]
#[collect(no_drop)]
pub struct OrphanManager<'gc> {
    orphans: Rc<Vec<Orphan<'gc>>>,

    /// The number of frames so far.
    frame: u64,
}

#[derive(Clone, Copy, Collect)]
#[collect(no_drop)]
struct Orphan<'gc> {
    object: DisplayObjectWeak<'gc>,

    /// The frame from which on the object is known to be in use.
    since: u64,
}

impl<'gc> OrphanManager<'gc> {
    /// How many frames orphans run normally for.
    const FULL_SPEED_FRAMES: u64 = 300;

    /// Afterwards, only one in this many frames advances them.
    const SLOW_INTERVAL: u64 = 20;

    fn orphans_mut(&mut self) -> &mut Vec<Orphan<'gc>> {
        Rc::make_mut(&mut self.orphans)
    }

    /// Adds a `MovieClip` to the orphan list. In AVM2, movies advance their
    /// frames even when they are not on a display list. Unfortunately,
    /// multiple SWFS rely on this behavior, so we need to match Flash's
    /// behavior. This should not be called manually - `movie_clip` will
    /// call it when necessary.
    pub fn add_orphan_obj(&mut self, dobj: DisplayObject<'gc>) {
        // Note: comparing pointers is correct because GcWeak keeps its allocation alive,
        // so the pointers can't overlap by accident.
        if self.position(dobj).is_none() {
            let since = self.frame;
            self.orphans_mut().push(Orphan {
                object: dobj.downgrade(),
                since,
            });
        }
    }

    fn position(&self, dobj: DisplayObject<'gc>) -> Option<usize> {
        self.orphans
            .iter()
            .position(|orphan| std::ptr::eq(orphan.object.as_ptr(), dobj.as_ptr()))
    }

    /// To be called when a script draws an object, which works for orphans, too.
    pub fn keep_running(&mut self, dobj: DisplayObject<'gc>) {
        let mut root = dobj;
        while let Some(parent) = root.parent() {
            root = parent;
        }
        if let Some(position) = self.position(root) {
            let since = self.frame;
            self.orphans_mut()[position].since = since;
        }
    }

    /// Calls `enter_frame` on the orphans.
    ///
    /// Movies may hold on to clips that they don't show, and that keep playing without anyone
    /// noticing. When such clips are large, that takes up more time than all that is visible. So
    /// like Flash Player does with movies that are hidden, this slows them down to a few frames
    /// per second.
    pub fn enter_frame(context: &mut UpdateContext<'gc>) {
        context.orphan_manager.frame += 1;
        let frame = context.orphan_manager.frame;
        let mut index = 0;

        Self::each_orphan(context, |orphan, dobj, context| {
            index += 1;
            let at_full_speed = frame - orphan.since <= Self::FULL_SPEED_FRAMES;
            if (at_full_speed || (frame + index) % Self::SLOW_INTERVAL == 0)
                && !dobj.base().enter_frame_idle()
            {
                dobj.enter_frame(context);
            }
        });
    }

    /// Calls the function for each orphan with something to construct or a script to run.
    pub fn each_orphan_obj(
        context: &mut UpdateContext<'gc>,
        mut f: impl FnMut(DisplayObject<'gc>, &mut UpdateContext<'gc>),
    ) {
        Self::each_orphan(context, |_, dobj, context| {
            if !dobj.base().construction_idle() {
                f(dobj, context);
            }
        });
    }

    fn each_orphan(
        context: &mut UpdateContext<'gc>,
        mut f: impl FnMut(&Orphan<'gc>, DisplayObject<'gc>, &mut UpdateContext<'gc>),
    ) {
        // Clone the Rc before iterating over it. Any modifications must go through
        // `Rc::make_mut` in `orphan_objects_mut`, which will leave this `Rc` unmodified.
        // This ensures that any orphan additions/removals done by `f` will not affect
        // the iteration in this method.
        let orphan_objs: Rc<_> = context.orphan_manager.orphans.clone();

        for orphan in orphan_objs.iter() {
            if let Some(dobj) = valid_orphan(orphan.object, context.gc()) {
                f(orphan, dobj, context);
            }
        }
    }

    /// Called at the end of `run_all_phases_avm2` - removes any movies
    /// that have been garbage collected, or are no longer orphans
    /// (they've since acquired a parent).
    pub fn cleanup_dead_orphans(&mut self, mc: &Mutation<'gc>) {
        self.orphans_mut().retain(|orphan| {
            if let Some(dobj) = valid_orphan(orphan.object, mc) {
                // All clips that become orphaned (have their parent removed, or start out with no parent)
                // get added to the orphan list. However, there's a distinction between clips
                // that are removed from a RemoveObject tag, and clips that are removed from ActionScript.
                //
                // Clips removed from a RemoveObject tag only stay on the orphan list until the end
                // of the frame - this lets them run a framescript (with 'this.parent == null')
                // before they're removed. After that, they're removed from the orphan list,
                // and will not be run in any way.
                //
                // Clips removed from ActionScript stay on the orphan list, and will be run
                // indefinitely (if there are no remaining strong references, they will eventually
                // be garbage collected).
                //
                // To detect this, we check 'placed_by_avm2_script'. This flag get set to 'true'
                // for objects constructed from ActionScript, and for objects moved around
                // in the timeline (add/remove child, swap depths) by ActionScript. A
                // RemoveObject tag will only affect objects instantiated by the timeline,
                // which have not been moved in the displaylist by ActionScript. Therefore,
                // any orphan we see that has 'placed_by_avm2_script()' should stay on the orphan
                // list, because it was not removed by a RemoveObject tag.
                dobj.placed_by_avm2_script()
            } else {
                false
            }
        });
    }
}

impl Default for OrphanManager<'_> {
    fn default() -> Self {
        Self {
            orphans: Rc::new(Vec::new()),
            frame: 0,
        }
    }
}

/// If the provided `DisplayObjectWeak` should have frames run, returns
/// Some(clip) with an upgraded `MovieClip`.
/// If this returns `None`, the entry should be removed from the orphan list.
fn valid_orphan<'gc>(
    dobj: DisplayObjectWeak<'gc>,
    mc: &Mutation<'gc>,
) -> Option<DisplayObject<'gc>> {
    dobj.upgrade(mc).filter(|dobj| dobj.parent().is_none())
}
