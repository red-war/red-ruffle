//! Keeps textures of bitmaps that aren't needed any more, to use them for other bitmaps of the same
//! size.
//!
//! Movies can make hundreds of small bitmaps for an effect, and drop them again after a few frames.
//! Creating a texture takes a lot longer than filling it.

use crate::Texture;
use std::collections::VecDeque;
use std::sync::Mutex;

/// Textures beyond this aren't kept.
const MAX_BYTES: u64 = 48 << 20;

/// How many frames to keep a texture for.
const MAX_AGE: u64 = 300;

#[derive(Default)]
pub struct TextureRecycler(Mutex<State>);

#[derive(Default)]
struct State {
    /// The number of frames that were submitted so far.
    frames: u64,

    /// The unused textures along with the number of frames when each was dropped, the oldest ones first.
    textures: VecDeque<(u64, Texture)>,

    /// The size of all of these.
    bytes: u64,
}

impl TextureRecycler {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0
            .lock()
            .expect("Should not be able to lock recursively")
    }

    /// Returns a texture with undefined contents, if there's one of that size.
    pub fn take(&self, width: u32, height: u32) -> Option<Texture> {
        let mut state = self.lock();
        let frames = state.frames;
        let index = state
            .textures
            .iter()
            // The frame that is being drawn can still use a texture after it was dropped. New contents
            // would get there first, because they don't wait for the submission of that frame.
            .take_while(|(dropped_at, _)| *dropped_at < frames)
            .position(|(_, t)| t.texture.width() == width && t.texture.height() == height)?;
        let (_, texture) = state.textures.remove(index)?;
        state.bytes -= size_in_bytes(&texture);
        Some(texture)
    }

    /// Keeps a texture unless there are too many.
    pub fn put(&self, texture: Texture) {
        let bytes = size_in_bytes(&texture);
        let mut state = self.lock();
        if state.bytes + bytes <= MAX_BYTES {
            let frames = state.frames;
            state.bytes += bytes;
            state.textures.push_back((frames, texture));
        } else {
            // Letting go of it doesn't need the lock
            drop(state);
            drop(texture);
        }
    }

    /// Lets go of all textures.
    pub fn clear(&self) {
        let mut state = self.lock();
        state.bytes = 0;
        let textures = std::mem::take(&mut state.textures);
        drop(state);
        drop(textures);
    }

    /// Has to be called after everything that was drawn for a frame is submitted.
    pub fn end_frame(&self) {
        let mut state = self.lock();
        state.frames += 1;
        let frames = state.frames;
        let is_old = |(dropped_at, _): &(u64, Texture)| *dropped_at + MAX_AGE < frames;
        let count = state.textures.iter().take_while(|t| is_old(t)).count();
        let old_textures: Vec<_> = state.textures.drain(..count).collect();
        state.bytes -= old_textures
            .iter()
            .map(|(_, t)| size_in_bytes(t))
            .sum::<u64>();
        drop(state);
        drop(old_textures);
    }
}

fn size_in_bytes(texture: &Texture) -> u64 {
    4 * u64::from(texture.texture.width()) * u64::from(texture.texture.height())
}
