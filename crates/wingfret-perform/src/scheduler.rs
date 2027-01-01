//! Sample-accurate event queue for notes, keyswitches and controllers.
//!
//! Fixed capacity (allocated once). Events are kept sorted by time; events at the same time keep
//! the order they were queued in. Times are absolute sample counts of the engine's clock, so an
//! event can be scheduled into a later block (strums, humanised timing, patterns).

use crate::event::InputEvent;

/// Queue capacity.
pub const SCHEDULER_CAPACITY: usize = 1024;
/// Controllers may fill the queue only this far: the rest is kept for notes, so a flood of
/// controller data (MPE, dense automation) can never push out a note-off and leave a note
/// hanging.
pub const CONTROLLER_CAPACITY: usize = SCHEDULER_CAPACITY * 3 / 4;

/// What a controller event sets; two events with the same target at the same time: only the
/// later one matters.
fn controller_target(ev: &InputEvent) -> Option<(u8, u8, u16, Option<i32>)> {
    match *ev {
        InputEvent::PitchBend { channel, .. } => Some((0, channel, 0, None)),
        InputEvent::ChannelPressure { channel, .. } => Some((1, channel, 0, None)),
        InputEvent::Cc { channel, cc, .. } => Some((2, channel, cc as u16, None)),
        InputEvent::NoteTuning { channel, key, voice_id, .. } => {
            Some((3, channel, key as u16, voice_id))
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    at: u64,
    /// Host timestamp before latency and humanisation.
    source: u64,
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
    ///
    /// A controller replaces one queued for the same target at the same time (only the last
    /// value counts), and is refused once controllers would take the room kept for notes.
    pub fn push(&mut self, at: u64, ev: InputEvent) -> bool {
        self.schedule(at, at, ev)
    }

    pub(crate) fn schedule(&mut self, source: u64, at: u64, ev: InputEvent) -> bool {
        // After every entry at or before `at`: equal times keep queue order.
        let i = self.items.partition_point(|e| e.at <= at);
        if let Some(target) = controller_target(&ev) {
            // Only coalesce across adjacent controllers at the same timestamp so a controller
            // arriving after a note-on at `at` is never moved ahead of that note-on.
            let same = self.items[..i]
                .iter()
                .rev()
                .take_while(|e| {
                    e.at == at
                        && controller_target(&e.ev).is_some()
                        && !matches!(e.ev, InputEvent::Cc { cc: 121, .. })
                })
                .position(|e| controller_target(&e.ev) == Some(target));
            if let Some(back) = same {
                self.items[i - 1 - back].ev = ev;
                return true;
            }
            if self.items.len() >= CONTROLLER_CAPACITY {
                self.overflow += 1;
                return false;
            }
        }
        if self.items.len() >= SCHEDULER_CAPACITY {
            self.overflow += 1;
            return false;
        }
        self.items.insert(i, Entry { at, source, ev });
        true
    }

    /// Do not let a later control overtake an earlier delayed note. Equal-source
    /// controls still belong to the same chord and run before its notes.
    pub(crate) fn control_time(&mut self, source: u64, base: u64) -> u64 {
        // With lookahead a note already queued for this timestamp can be early.
        let mut at = base;
        for e in self.items.iter().rev().take_while(|e| e.at >= source) {
            if matches!(e.ev, InputEvent::NoteOn { velocity, .. } if velocity > 0.0) {
                if e.source < source {
                    at = at.max(e.at + 1);
                    break;
                }
                if e.source == source {
                    at = at.min(e.at);
                }
            }
        }
        // An early note can arrive before its own keyswitch in the same host
        // sample. If a previous delayed pluck held the switch back, move that
        // note with it. Keep the order of the group and use the reserved space.
        let mut i = self.items.partition_point(|e| e.at < source);
        while i < self.items.len() && self.items[i].at < at {
            if self.items[i].source == source {
                let mut entry = self.items.remove(i);
                entry.at = at;
                let dest = self.items.partition_point(|e| e.at <= at);
                self.items.insert(dest, entry);
            } else {
                i += 1;
            }
        }
        at
    }

    /// Cancel late events from before a panic, preserving earlier audio and later input.
    pub(crate) fn cancel_notes(&mut self, source: u64, at: u64) {
        self.items.retain(|e| {
            e.source > source
                || e.at < at
                || !matches!(
                    e.ev,
                    InputEvent::NoteOn { .. }
                        | InputEvent::NoteOff { .. }
                        | InputEvent::Choke { .. }
                        | InputEvent::NoteTuning { .. }
                )
        });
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
    /// in the queue and satisfy `allow` (lookahead mode gathers a chord played slightly apart,
    /// without pulling in keyswitches or stroke keys). Stops at the first non-matching event.
    pub fn pop_note_ons_until(
        &mut self,
        until: u64,
        out: &mut [InputEvent],
        mut allow: impl FnMut(&InputEvent) -> bool,
    ) -> usize {
        let mut n = 0;
        while n < out.len()
            && self.items.get(n).is_some_and(|e| {
                e.at <= until
                    && matches!(e.ev, InputEvent::NoteOn { velocity, .. } if velocity > 0.0)
                    && allow(&e.ev)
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

    pub fn retain(&mut self, mut f: impl FnMut(&T) -> bool) {
        self.items.retain(|(_, v)| f(v));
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

    fn bend(value: f32) -> InputEvent {
        InputEvent::PitchBend { channel: 0, value }
    }

    #[test]
    fn controllers_at_the_same_time_keep_only_the_last_value() {
        let mut s = Scheduler::new();
        s.push(10, on(60));
        for v in [0.1, 0.2, 0.3] {
            s.push(10, bend(v));
        }
        s.push(10, InputEvent::Cc { channel: 0, cc: 1, value: 0.5 });
        s.push(10, bend(0.4));
        s.push(11, bend(0.9));
        assert_eq!(s.len(), 4, "one note, one bend and one CC at 10, a bend at 11");
        let mut out = [off(0); 8];
        let n = s.pop_due(11, &mut out);
        assert_eq!(n, 4);
        assert!(matches!(out[1], InputEvent::PitchBend { value, .. } if value == 0.4));
        assert!(matches!(out[3], InputEvent::PitchBend { value, .. } if value == 0.9));
    }

    #[test]
    fn reset_separates_controller_updates_at_the_same_time() {
        let mut s = Scheduler::new();
        let reset = InputEvent::Cc { channel: 0, cc: 121, value: 0. };
        for ev in [bend(0.1), reset, bend(0.3)] {
            s.push(10, ev);
        }
        let mut out = [off(0); 3];
        assert_eq!(s.pop_due(10, &mut out), 3);
        assert!(matches!(out[2], InputEvent::PitchBend { value: 0.3, .. }));
    }

    #[test]
    fn controllers_leave_room_for_note_offs() {
        let mut s = Scheduler::new();
        for i in 0..SCHEDULER_CAPACITY {
            s.push(i as u64, bend(0.0));
        }
        assert_eq!(s.len(), CONTROLLER_CAPACITY);
        for k in 0..100 {
            assert!(s.push(5_000, off(k)), "note-off {k} refused");
        }
    }
}
