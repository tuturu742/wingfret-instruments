//! Hand-over of engines built off the audio thread (instrument switching).
//!
//! The builder thread builds an engine (which allocates) and offers it; the audio thread takes
//! it from a lock-free queue and hands the old engine back the same way, to be dropped by the
//! builder thread. The audio thread never allocates, frees or waits.

use crossbeam_queue::ArrayQueue;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;
use wingfret_perform::Engine;

/// An engine, the instrument it plays and that instrument's selector index.
pub struct Built {
    pub index: usize,
    pub generation: u64,
    pub engine: Engine,
    pub def: wingfret_instrument::InstrumentDef,
}

/// One-slot hand-over in each direction: new objects in, old ones back out to be dropped off the
/// audio thread.
pub struct Handover<T> {
    incoming: ArrayQueue<Box<T>>,
    retired: ArrayQueue<Box<T>>,
}

/// Engines for instrument switching.
pub type EngineSwap = Handover<Built>;

impl<T> Default for Handover<T> {
    fn default() -> Self {
        Self { incoming: ArrayQueue::new(1), retired: ArrayQueue::new(1) }
    }
}

impl<T> Handover<T> {
    /// Background thread: offer a new object (replacing one not yet taken, which is dropped
    /// here).
    pub fn offer(&self, b: Box<T>) {
        drop(self.incoming.force_push(b));
    }

    /// Audio thread: take the offered engine, if there is one and the previous one has been
    /// collected (so the old engine can be handed back without freeing it here).
    pub fn take(&self) -> Option<Box<T>> {
        if !self.retired.is_empty() {
            return None;
        }
        self.incoming.pop()
    }

    /// Audio thread: hand the old engine back for the background thread to drop. `take` only
    /// succeeds when this queue is empty, so the push always fits.
    pub fn retire(&self, b: Box<T>) {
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

/// A thread owned by one plugin instance that builds engines on request and drops retired ones.
///
/// nice-plug's task queue is not used for this: its worker thread is shared between instances
/// and stops when it receives a task for an instance that has just been destroyed, after which
/// destroying the next instance aborts. This thread is stopped and joined when its plugin is.
pub struct Builder {
    shared: Arc<BuilderShared>,
    handle: Option<JoinHandle<()>>,
}

struct BuilderShared {
    /// `(sample rate bits << 32) | (index + 1)`; 0 = nothing requested.
    request: AtomicU64,
    /// Bumped on activation to invalidate any build started before deactivation.
    generation: AtomicU64,
    stop: AtomicBool,
}

/// How often the builder looks for work.
const POLL: Duration = Duration::from_millis(5);

impl Builder {
    /// Starts the thread; `build(index, sample_rate, generation)` runs on it when asked, `poll`
    /// every few milliseconds (other loading work).
    pub fn spawn(
        swap: Arc<EngineSwap>,
        build: impl Fn(usize, f32, u64) -> Box<Built> + Send + 'static,
        mut poll: impl FnMut() + Send + 'static,
    ) -> Self {
        let shared = Arc::new(BuilderShared {
            request: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let s = shared.clone();
        let handle = std::thread::Builder::new()
            .name("wingfret-builder".into())
            .spawn(move || {
                while !s.stop.load(Ordering::Acquire) {
                    let generation = s.generation.load(Ordering::Acquire);
                    let r = s.request.swap(0, Ordering::AcqRel);
                    if r != 0 {
                        let index = (r & 0xffff_ffff) as usize - 1;
                        let sample_rate = f32::from_bits((r >> 32) as u32);
                        swap.offer(build(index, sample_rate, generation));
                    }
                    swap.collect();
                    poll();
                    std::thread::park_timeout(POLL);
                }
                swap.collect();
            })
            .ok();
        Self { shared, handle }
    }

    /// Audio thread: ask for an engine (replaces an earlier request not started yet). Only an
    /// atomic store: no allocation, lock or system call.
    pub fn request(&self, index: usize, sample_rate: f32) {
        let r = ((sample_rate.to_bits() as u64) << 32) | (index as u64 + 1);
        self.shared.request.store(r, Ordering::Release);
    }

    /// Main thread (activation): clear any unstarted request and bump the generation so any
    /// in-flight build from before deactivation is discarded when it finishes.
    pub fn cancel(&self) -> u64 {
        self.shared.request.store(0, Ordering::Release);
        self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1
    }
}

impl Drop for Builder {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn builder_builds_on_request_and_stops_when_dropped() {
        let swap = Arc::new(EngineSwap::default());
        let def = crate::builtin_instrument();
        let b = Builder::spawn(
            swap.clone(),
            move |index, sample_rate, generation| {
                Box::new(Built {
                    index,
                    generation,
                    engine: Engine::new(def.clone(), sample_rate),
                    def: def.clone(),
                })
            },
            || {},
        );
        b.request(2, 44_100.0);
        let t = Instant::now();
        let built = loop {
            if let Some(x) = swap.take() {
                break x;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "nothing built");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(built.index, 2);
        assert_eq!(built.engine.sample_rate(), 44_100.0);
        swap.retire(built);
        drop(b);
        assert!(swap.retired.is_empty(), "retired engine left behind");
    }
}
