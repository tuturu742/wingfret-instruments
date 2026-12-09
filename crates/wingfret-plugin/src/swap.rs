//! Hand-over of engines built off the audio thread (instrument switching).
//!
//! The background thread builds an engine (which allocates) and offers it; the audio thread takes
//! it from a lock-free queue and hands the old engine back the same way, to be dropped by the
//! background thread. The audio thread never allocates, frees or waits.

use crossbeam_queue::ArrayQueue;
use wingfret_perform::Engine;

/// An engine and the index of the instrument it plays.
pub struct Built {
    pub index: usize,
    pub engine: Engine,
}

pub struct EngineSwap {
    incoming: ArrayQueue<Box<Built>>,
    retired: ArrayQueue<Box<Built>>,
}

impl Default for EngineSwap {
    fn default() -> Self {
        Self { incoming: ArrayQueue::new(1), retired: ArrayQueue::new(1) }
    }
}

impl EngineSwap {
    /// Background thread: offer a new engine (replacing one not yet taken, which is dropped
    /// here).
    pub fn offer(&self, b: Box<Built>) {
        drop(self.incoming.force_push(b));
    }

    /// Audio thread: take the offered engine, if there is one and the previous one has been
    /// collected (so the old engine can be handed back without freeing it here).
    pub fn take(&self) -> Option<Box<Built>> {
        if !self.retired.is_empty() {
            return None;
        }
        self.incoming.pop()
    }

    /// Audio thread: hand the old engine back for the background thread to drop. `take` only
    /// succeeds when this queue is empty, so the push always fits.
    pub fn retire(&self, b: Box<Built>) {
        let rejected = self.retired.push(b);
        debug_assert!(rejected.is_ok());
        // Never reached after a successful `take`; if it were, leaking beats freeing here.
        if let Err(b) = rejected {
            std::mem::forget(b);
        }
    }

    /// Background thread: drop the retired engine.
    pub fn collect(&self) {
        while let Some(b) = self.retired.pop() {
            drop(b);
        }
    }
}
