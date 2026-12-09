//! Sample-accurate event queue for notes, keyswitches and controllers.
//!
//! Fixed capacity (allocated once). Events are kept sorted by time; events at the same time keep
//! the order they were queued in. Times are absolute sample counts of the engine's clock, so an
//! event can be scheduled into a later block (strums, humanised timing, patterns).

use crate::event::InputEvent;

/// Queue capacity.
pub const SCHEDULER_CAPACITY: usize = 1024;

#[derive(Debug, Clone, Copy)]
struct Entry {
    at: u64,
    ev: InputEvent,
}

/// What to do with queued future events when the transport jumps or stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flush {
    /// Drop future note-ons; deliver future note-offs, chokes and controllers now, so nothing
    /// hangs and controllers end in their latest state.
    Resync,
    /// Drop everything (panic).
    All,
}

#[derive(Debug, Clone)]
pub struct Scheduler {
    items: Vec<Entry>,
    /// Events refused because the queue was full.
    pub overflow: u32,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    /// Allocates the queue. Not real-time safe; everything else is.
    pub fn new() -> Self {
        Self { items: Vec::with_capacity(SCHEDULER_CAPACITY), overflow: 0 }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Queue `ev` at absolute sample `at`. Returns false (and counts an overflow) when full.
    pub fn push(&mut self, at: u64, ev: InputEvent) -> bool {
        if self.items.len() >= SCHEDULER_CAPACITY {
            self.overflow += 1;
            return false;
        }
        // After every entry at or before `at`: equal times keep queue order.
        let i = self.items.partition_point(|e| e.at <= at);
        self.items.insert(i, Entry { at, ev });
        true
    }

    /// Time of the earliest queued event.
    pub fn next_time(&self) -> Option<u64> {
        self.items.first().map(|e| e.at)
    }

    /// Move every event due at or before `now` into `out` (in order); returns how many. Events
    /// that do not fit stay queued for the next call.
    pub fn pop_due(&mut self, now: u64, out: &mut [InputEvent]) -> usize {
        let due = self.items.partition_point(|e| e.at <= now).min(out.len());
        for (o, e) in out.iter_mut().zip(self.items.drain(..due)) {
            *o = e.ev;
        }
        due
    }

    /// After a batch was popped at `now`: also pop note-ons queued up to `until` that come next
    /// in the queue (lookahead mode gathers a chord played slightly apart). Stops at the first
    /// event that is not a note-on.
    pub fn pop_note_ons_until(&mut self, until: u64, out: &mut [InputEvent]) -> usize {
        let mut n = 0;
        while n < out.len()
            && self.items.get(n).is_some_and(|e| {
                e.at <= until
                    && matches!(e.ev, InputEvent::NoteOn { velocity, .. } if velocity > 0.0)
            })
        {
            n += 1;
        }
        for (o, e) in out.iter_mut().zip(self.items.drain(..n)) {
            *o = e.ev;
        }
        n
    }

    /// Clear future events after a transport jump or stop. Events that must still happen are
    /// moved to `now`.
    pub fn flush(&mut self, now: u64, mode: Flush) {
        match mode {
            Flush::All => self.items.clear(),
            Flush::Resync => {
                self.items.retain(|e| {
                    e.at <= now
                        || !matches!(e.ev, InputEvent::NoteOn { velocity, .. } if velocity > 0.0)
                });
                for e in self.items.iter_mut() {
                    e.at = e.at.min(now);
                }
                // Moving times to `now` keeps the order (all moved entries were later than `now`).
            }
        }
    }
}

/// Fixed-capacity queue of string-level events at absolute sample times (strokes of a strum).
#[derive(Debug, Clone)]
pub struct TimedQueue<T: Copy> {
    items: Vec<(u64, T)>,
    cap: usize,
    pub overflow: u32,
}

impl<T: Copy> TimedQueue<T> {
    /// Allocates. Not real-time safe; everything else is.
    pub fn new(cap: usize) -> Self {
        Self { items: Vec::with_capacity(cap), cap, overflow: 0 }
    }

    pub fn push(&mut self, at: u64, v: T) -> bool {
        if self.items.len() >= self.cap {
            self.overflow += 1;
            return false;
        }
        let i = self.items.partition_point(|e| e.0 <= at);
        self.items.insert(i, (at, v));
        true
    }

    pub fn next_time(&self) -> Option<u64> {
        self.items.first().map(|e| e.0)
    }

    /// Remove and return the first item due at or before `now`.
    pub fn pop_due(&mut self, now: u64) -> Option<T> {
        if self.items.first().is_some_and(|e| e.0 <= now) {
            Some(self.items.remove(0).1)
        } else {
            None
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(key: u8) -> InputEvent {
        InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None }
    }

    fn off(key: u8) -> InputEvent {
        InputEvent::NoteOff { channel: 0, key, voice_id: None }
    }

    #[test]
    fn events_come_out_in_time_order_and_stable() {
        let mut s = Scheduler::new();
        s.push(300, on(3));
        s.push(100, on(1));
        s.push(100, on(2));
        s.push(200, off(1));
        let mut out = [InputEvent::AllNotesOff; 8];
        assert_eq!(s.pop_due(99, &mut out), 0);
        assert_eq!(s.pop_due(100, &mut out), 2);
        assert_eq!(&out[..2], &[on(1), on(2)]);
        assert_eq!(s.next_time(), Some(200));
        assert_eq!(s.pop_due(1000, &mut out), 2);
        assert_eq!(&out[..2], &[off(1), on(3)]);
    }

    #[test]
    fn events_cross_blocks() {
        // A strum scheduled across three 64-sample blocks.
        let mut s = Scheduler::new();
        for i in 0..6 {
            s.push(i * 40, on(40 + i as u8));
        }
        let mut out = [InputEvent::AllNotesOff; 8];
        let mut got = Vec::new();
        for block in 0..4u64 {
            let end = block * 64 + 63;
            let n = s.pop_due(end, &mut out);
            got.push(n);
        }
        assert_eq!(got, vec![2, 2, 1, 1]); // 0,40 | 80,120 | 160 | 200
    }

    #[test]
    fn resync_keeps_note_offs_and_drops_future_note_ons() {
        let mut s = Scheduler::new();
        s.push(10, on(1));
        s.push(500, off(1));
        s.push(600, on(2));
        s.push(700, InputEvent::Cc { channel: 0, cc: 64, value: 0.0 });
        s.flush(50, Flush::Resync);
        let mut out = [InputEvent::AllNotesOff; 8];
        assert_eq!(s.pop_due(50, &mut out), 3);
        assert_eq!(out[0], on(1));
        assert_eq!(out[1], off(1));
        assert!(matches!(out[2], InputEvent::Cc { .. }));
        assert!(s.is_empty());
    }

    #[test]
    fn panic_clears_everything_and_overflow_is_counted() {
        let mut s = Scheduler::new();
        for i in 0..SCHEDULER_CAPACITY + 5 {
            s.push(i as u64, on(60));
        }
        assert_eq!(s.len(), SCHEDULER_CAPACITY);
        assert_eq!(s.overflow, 5);
        s.flush(0, Flush::All);
        assert!(s.is_empty());
    }

    #[test]
    fn small_output_buffer_leaves_the_rest_queued() {
        let mut s = Scheduler::new();
        for k in 0..5 {
            s.push(0, on(k));
        }
        let mut out = [InputEvent::AllNotesOff; 3];
        assert_eq!(s.pop_due(0, &mut out), 3);
        assert_eq!(s.pop_due(0, &mut out), 2);
        assert_eq!(out[0], on(3));
    }
}
