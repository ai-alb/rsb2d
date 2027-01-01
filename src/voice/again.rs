//! A switch of voice while reading: the reading starts again with the new voice, at the word it had come to
//! (`design.md` D58). A child of `voice.rs`, which is full.

use std::sync::atomic::Ordering;

use super::Voice;

impl Voice {
    /// Starts the reading again where it is, paused if it was. False: nothing to go on with (no reading, or one that
    /// is over), so nothing was done.
    pub fn again(&mut self) -> bool {
        if !self.busy() || self.ended() {
            return false;
        }
        let Some((ctx, blocks)) = self.last.clone() else { return false };
        let c = &self.control;
        // the word being said; none yet: the sentence, or the place the reading was asked to start from
        let (block, byte) = if c.word_on.load(Ordering::Relaxed) {
            (c.word_block.load(Ordering::Relaxed), c.word_from.load(Ordering::Relaxed))
        } else {
            (c.block.load(Ordering::Relaxed), c.from.load(Ordering::Relaxed))
        };
        let paused = self.paused();
        self.start(ctx, blocks, block, Some(byte));
        self.control.paused.store(paused, Ordering::Relaxed);
        true
    }
}
