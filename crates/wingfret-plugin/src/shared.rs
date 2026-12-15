//! Lock-free state the audio thread publishes for the fretboard view.
//!
//! Plain atomics, written once per block by the audio thread and read by the GUI. Values may be
//! from different blocks for a moment; the view is redrawn on the next change.

use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use wingfret_instrument::InstrumentDef;
use wingfret_instrument::MAX_STRINGS;
use wingfret_perform::{Articulation, FingeringView};

const SILENT: u32 = u32::MAX;

#[derive(Debug)]
pub struct Shared {
    frets: [AtomicU32; MAX_STRINGS],
    held: AtomicU32,
    hand: AtomicU32,
    hand_locked: AtomicBool,
    articulation: AtomicU8,
    palm: AtomicU32,
    dropped: AtomicU32,
    out_of_range: AtomicU32,
    /// The instrument being played, for the view. Written off the audio thread when the
    /// instrument changes; `instrument_gen` counts the changes.
    instrument: RwLock<Option<InstrumentDef>>,
    instrument_gen: AtomicU32,
    /// User IR: bumped when the path changes (load again); the session rate (bits; 0 = not
    /// active) the IR must be prepared for; a line for the GUI about the last load.
    ir_gen: AtomicU32,
    /// The user IR loaded last: `(generation << 32) | sample rate bits`.
    ir_loaded: AtomicU64,
    rate: AtomicU32,
    ir_status: RwLock<String>,
    /// Click-to-play from the instrument window: the last press, `(seq << 16) | (string << 8) |
    /// fret` (0 = none yet), the `seq` of the last released press, and a monotonic counter that
    /// survives editor close/reopen.
    audition_press: AtomicU32,
    audition_release: AtomicU32,
    audition_next: AtomicU32,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            frets: std::array::from_fn(|_| AtomicU32::new(SILENT)),
            held: AtomicU32::new(0),
            hand: AtomicU32::new(1.0f32.to_bits()),
            hand_locked: AtomicBool::new(false),
            articulation: AtomicU8::new(0),
            palm: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
            out_of_range: AtomicU32::new(0),
            instrument: RwLock::new(None),
            instrument_gen: AtomicU32::new(0),
            ir_gen: AtomicU32::new(0),
            ir_loaded: AtomicU64::new(u64::MAX),
            rate: AtomicU32::new(0),
            ir_status: RwLock::new(String::new()),
            audition_press: AtomicU32::new(0),
            audition_release: AtomicU32::new(0),
            audition_next: AtomicU32::new(0),
        }
    }
}

/// What the GUI reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub frets: [Option<f32>; MAX_STRINGS],
    pub held: [bool; MAX_STRINGS],
    pub hand: f32,
    pub hand_locked: bool,
    pub articulation: Articulation,
    pub palm: f32,
    pub dropped: u32,
    pub out_of_range: u32,
}

/// A click-to-play press as the audio thread reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Audition {
    pub seq: u16,
    pub string: u8,
    pub fret: u8,
}

impl Shared {
    /// GUI: allocate a non-zero press sequence number that survives editor close/reopen.
    pub fn next_audition_seq(&self) -> u16 {
        loop {
            let n = (self.audition_next.fetch_add(1, Ordering::AcqRel).wrapping_add(1)) as u16;
            if n != 0 {
                return n;
            }
        }
    }

    /// GUI: a fret was pressed in the instrument window (`seq` counts presses, never 0).
    pub fn audition_press(&self, seq: u16, string: u8, fret: u8) {
        let word = ((seq as u32) << 16) | ((string as u32) << 8) | fret as u32;
        self.audition_press.store(word, Ordering::Release);
    }

    /// GUI: the press `seq` was released.
    pub fn audition_release(&self, seq: u16) {
        self.audition_release.store(seq as u32, Ordering::Release);
    }

    /// Audio thread: the last press (if any) and the last released press. Real-time safe.
    pub fn audition(&self) -> (Option<Audition>, u16) {
        let w = self.audition_press.load(Ordering::Acquire);
        let press = (w != 0).then_some(Audition {
            seq: (w >> 16) as u16,
            string: (w >> 8) as u8,
            fret: w as u8,
        });
        (press, self.audition_release.load(Ordering::Acquire) as u16)
    }
    /// GUI: the user IR path changed; load it again.
    pub fn request_ir_load(&self) {
        self.ir_gen.fetch_add(1, Ordering::AcqRel);
    }

    pub fn ir_generation(&self) -> u32 {
        self.ir_gen.load(Ordering::Acquire)
    }

    /// Not on the audio thread: the user IR of generation `generation` was loaded for `rate`.
    pub fn set_ir_loaded(&self, generation: u32, rate: f32) {
        self.ir_loaded
            .store(((generation as u64) << 32) | rate.to_bits() as u64, Ordering::Release);
    }

    /// Whether the user IR of the current generation is loaded for `rate`.
    pub fn ir_is_loaded(&self, rate: f32) -> bool {
        let want = ((self.ir_generation() as u64) << 32) | rate.to_bits() as u64;
        self.ir_loaded.load(Ordering::Acquire) == want
    }

    /// Main thread (activation): the session sample rate.
    pub fn set_rate(&self, fs: f32) {
        self.rate.store(fs.to_bits(), Ordering::Release);
    }

    pub fn rate(&self) -> f32 {
        f32::from_bits(self.rate.load(Ordering::Acquire))
    }

    /// Not on the audio thread.
    pub fn set_ir_status(&self, s: impl Into<String>) {
        if let Ok(mut st) = self.ir_status.write() {
            *st = s.into();
        }
    }

    pub fn ir_status(&self) -> String {
        self.ir_status.read().map(|s| s.clone()).unwrap_or_default()
    }

    /// Not on the audio thread: the instrument changed.
    pub fn set_instrument(&self, def: &InstrumentDef) {
        if let Ok(mut i) = self.instrument.write() {
            *i = Some(def.clone());
        }
        self.instrument_gen.fetch_add(1, Ordering::AcqRel);
    }

    /// GUI: the instrument, if it changed since generation `seen`.
    pub fn instrument_since(&self, seen: u32) -> Option<(u32, InstrumentDef)> {
        let g = self.instrument_gen.load(Ordering::Acquire);
        if g == seen {
            return None;
        }
        let i = self.instrument.read().ok()?;
        i.clone().map(|d| (g, d))
    }

    /// Audio thread: publish the current fingering. Real-time safe.
    pub fn publish(&self, v: &FingeringView, dropped: u32, out_of_range: u32) {
        let mut held = 0u32;
        for s in 0..MAX_STRINGS {
            let bits = v.frets[s].map_or(SILENT, f32::to_bits);
            self.frets[s].store(bits, Ordering::Relaxed);
            if v.held[s] {
                held |= 1 << s;
            }
        }
        self.held.store(held, Ordering::Relaxed);
        self.hand.store(v.hand.to_bits(), Ordering::Relaxed);
        self.hand_locked.store(v.hand_lock.is_some(), Ordering::Relaxed);
        self.articulation.store(v.articulation.index(), Ordering::Relaxed);
        self.palm.store(v.palm.to_bits(), Ordering::Relaxed);
        self.dropped.store(dropped, Ordering::Relaxed);
        self.out_of_range.store(out_of_range, Ordering::Relaxed);
    }

    /// GUI thread: read the latest state.
    pub fn snapshot(&self) -> Snapshot {
        let held = self.held.load(Ordering::Relaxed);
        Snapshot {
            frets: std::array::from_fn(|s| {
                let b = self.frets[s].load(Ordering::Relaxed);
                (b != SILENT).then(|| f32::from_bits(b))
            }),
            held: std::array::from_fn(|s| held & (1 << s) != 0),
            hand: f32::from_bits(self.hand.load(Ordering::Relaxed)),
            hand_locked: self.hand_locked.load(Ordering::Relaxed),
            articulation: Articulation::from_index(self.articulation.load(Ordering::Relaxed)),
            palm: f32::from_bits(self.palm.load(Ordering::Relaxed)),
            dropped: self.dropped.load(Ordering::Relaxed),
            out_of_range: self.out_of_range.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_round_trips_the_view() {
        let sh = Shared::default();
        let mut v = FingeringView {
            frets: [None; MAX_STRINGS],
            held: [false; MAX_STRINGS],
            hand: 5.0,
            hand_lock: Some(5.0),
            articulation: Articulation::Slide,
            palm: 0.25,
        };
        v.frets[0] = Some(0.0);
        v.frets[3] = Some(7.0);
        v.held[3] = true;
        sh.publish(&v, 2, 1);
        let s = sh.snapshot();
        assert_eq!(s.frets[0], Some(0.0));
        assert_eq!(s.frets[3], Some(7.0));
        assert_eq!(s.frets[1], None);
        assert!(s.held[3] && !s.held[0]);
        assert_eq!(s.hand, 5.0);
        assert!(s.hand_locked);
        assert_eq!(s.articulation, Articulation::Slide);
        assert_eq!((s.dropped, s.out_of_range), (2, 1));
    }
}
