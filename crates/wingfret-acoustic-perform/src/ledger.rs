//! Note ledger (A4): which attack a release belongs to.
//!
//! Fixed 64 entries in arrival order, no allocation. From the Acoustic brief:
//! * an entry lives from its attack to its release, pedal or not; the pedal is the engine's;
//! * a MIDI release ([`NoteTarget::Oldest`]) consumes the oldest entry of its channel and key;
//! * a host selector ([`NoteTarget::Matching`]) removes every entry it selects, and never
//!   falls back to another note when its ID is absent;
//! * an entry whose course was taken by a later attack is marked stolen and stays until its
//!   release, so that release cannot damp the new note;
//! * a full ledger rejects the attack and never evicts. The rejected attack's release will
//!   still arrive if it is an anonymous MIDI note, so it is counted per channel and key; while
//!   that count is above zero the key refuses new attacks. A MIDI release pays one after the
//!   stored entries of its key; a selector without an ID pays all it covers; an ID never pays;
//! * diagnostic counters saturate;
//! * a count that saturates quarantines the key until [`Ledger::clear`] (reset, panic, CC123).

use wingfret_acoustic_def::{CourseIndex, Gesture, MAX_COURSES, Note, NoteTarget};

pub const LEDGER_CAPACITY: usize = 64;
/// Rejected attacks still owed a release, per channel and key, before the key is quarantined.
pub const UNMATCHED_LIMIT: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub note: Note,
    pub course: CourseIndex,
    /// Absolute fret the note stops its course at.
    pub stop_frets: u8,
    /// Generation of the attack, from the pair scheduler.
    pub generation: u64,
    /// A later attack took the course; releasing this entry must not damp it.
    pub stolen: bool,
    /// Attack strength in 1/65535 steps, kept for a triggered stroke that sounds the note later.
    pub velocity: u16,
    /// Course the note asked for, kept apart from the course it owns.
    pub requested: Option<CourseIndex>,
    pub gesture: Gesture,
    /// Set by `admit`: tells apart two admissions of the same note.
    pub serial: u64,
}

/// Course of a held target that no stroke has placed yet (triggered strum mode).
pub const UNASSIGNED: CourseIndex = CourseIndex(u8::MAX);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// 64 notes are held.
    Full,
    /// Earlier rejected attacks on this key still await their releases.
    Draining,
    /// The key overflowed its counter and stays refused until the ledger is cleared.
    Quarantined,
    /// Channel, key or ID out of range.
    Invalid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub rejected_full: u32,
    pub rejected_draining: u32,
    pub rejected_quarantined: u32,
    /// Releases that matched neither an entry nor an owed release.
    pub unmatched_releases: u32,
    pub stolen: u32,
}

#[derive(Clone, Debug)]
pub struct Ledger {
    entries: [Option<Entry>; LEDGER_CAPACITY],
    len: usize,
    owed: [[u8; 128]; 16],
    counters: Counters,
    next_serial: u64,
}

impl Default for Ledger {
    fn default() -> Self {
        Self::new()
    }
}

impl Ledger {
    pub fn new() -> Self {
        Self {
            entries: [None; LEDGER_CAPACITY],
            len: 0,
            owed: [[0; 128]; 16],
            counters: Counters::default(),
            next_serial: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Entries, oldest first.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries[..self.len].iter().flatten()
    }

    /// Entries, oldest first, for a stroke that places or re-places held targets.
    pub fn entries_mut(&mut self) -> impl Iterator<Item = &mut Entry> {
        self.entries[..self.len].iter_mut().flatten()
    }

    /// Releases owed by rejected attacks on this channel and key.
    pub fn owed(&self, channel: u8, key: u8) -> u8 {
        self.owed
            .get(usize::from(channel))
            .and_then(|k| k.get(usize::from(key)))
            .copied()
            .unwrap_or(0)
    }

    pub fn is_quarantined(&self, channel: u8, key: u8) -> bool {
        self.owed(channel, key) == UNMATCHED_LIMIT
    }

    /// Quarantined keys for the display snapshot, as (channel, key), in order. Returns the count
    /// written; keys beyond `out` are not reported.
    pub fn quarantined(&self, out: &mut [(u8, u8)]) -> usize {
        let mut n = 0;
        for (channel, keys) in self.owed.iter().enumerate() {
            for (key, &count) in keys.iter().enumerate() {
                if count == UNMATCHED_LIMIT && n < out.len() {
                    out[n] = (channel as u8, key as u8);
                    n += 1;
                }
            }
        }
        n
    }

    /// Keys that still owe a release, quarantined ones included, for the display snapshot, as
    /// (channel, key, releases owed), in order. An attack on such a key is refused until the
    /// releases arrive. Returns the count written; keys beyond `out` are not reported.
    pub fn owing(&self, out: &mut [(u8, u8, u8)]) -> usize {
        let mut n = 0;
        for (channel, keys) in self.owed.iter().enumerate() {
            for (key, &count) in keys.iter().enumerate() {
                if count > 0 && n < out.len() {
                    out[n] = (channel as u8, key as u8, count);
                    n += 1;
                }
            }
        }
        n
    }

    /// Whether an attack on `note` would be stored, without changing anything. The engine asks
    /// before it solves and sounds the note.
    pub fn check(&self, note: Note) -> Result<(), Rejected> {
        if !note.is_valid() {
            return Err(Rejected::Invalid);
        }
        match self.owed(note.channel, note.key) {
            UNMATCHED_LIMIT => Err(Rejected::Quarantined),
            1.. => Err(Rejected::Draining),
            0 if self.len == LEDGER_CAPACITY => Err(Rejected::Full),
            0 => Ok(()),
        }
    }

    /// Records an attack that will not sound. An anonymous (MIDI) attack will still send its
    /// release, so that release is owed. An attack with a host ID owes nothing: its release
    /// names an ID that is not stored and so can never reach another note.
    /// Call with the error [`Self::check`] returned. Invalid notes are ignored whatever `why`.
    pub fn reject(&mut self, note: Note, why: Rejected) {
        if !note.is_valid() {
            return;
        }
        let counter = match why {
            Rejected::Invalid => return,
            Rejected::Full => &mut self.counters.rejected_full,
            Rejected::Draining => &mut self.counters.rejected_draining,
            Rejected::Quarantined => &mut self.counters.rejected_quarantined,
        };
        *counter = counter.saturating_add(1);
        if note.note_id.is_none() {
            let owed = &mut self.owed[usize::from(note.channel)][usize::from(note.key)];
            *owed = owed.saturating_add(1);
        }
    }

    /// Stores a sounding attack and marks older entries on its course as stolen.
    /// Returns the rejection, already recorded, if it cannot be stored.
    pub fn admit(&mut self, entry: Entry) -> Result<(), Rejected> {
        if let Err(why) = self.check(entry.note) {
            self.reject(entry.note, why);
            return Err(why);
        }
        for older in self.entries[..self.len].iter_mut().flatten() {
            if entry.course != UNASSIGNED && older.course == entry.course && !older.stolen {
                older.stolen = true;
                self.counters.stolen = self.counters.stolen.saturating_add(1);
            }
        }
        self.entries[self.len] = Some(Entry { stolen: false, serial: self.next_serial, ..entry });
        self.next_serial += 1;
        self.len += 1;
        Ok(())
    }

    /// Removes the entries `target` releases and writes them to `out`, oldest first.
    /// Returns how many. With nothing stored to release, an owed release is absorbed instead.
    pub fn release(&mut self, target: NoteTarget, out: &mut [Entry; LEDGER_CAPACITY]) -> usize {
        if !target.is_valid() {
            return 0;
        }
        let oldest_only = matches!(target, NoteTarget::Oldest { .. });
        let (mut kept, mut released) = (0, 0);
        for i in 0..self.len {
            let Some(entry) = self.entries[i].take() else { continue };
            if target.selects(entry.note) && !(oldest_only && released == 1) {
                out[released] = entry;
                released += 1;
            } else {
                self.entries[kept] = Some(entry);
                kept += 1;
            }
        }
        self.len = kept;
        let paid = self.absorb(target, released);
        if released == 0 && !paid {
            self.counters.unmatched_releases = self.counters.unmatched_releases.saturating_add(1);
        }
        released
    }

    /// Forgets everything held, owed and quarantined. Counters survive; see [`Self::reset`].
    pub fn clear(&mut self) {
        self.entries = [None; LEDGER_CAPACITY];
        self.len = 0;
        self.owed = [[0; 128]; 16];
    }

    /// Forgets owed releases and quarantine on one channel (CC123) without touching entries.
    pub fn forgive(&mut self, channel: u8) {
        if let Some(keys) = self.owed.get_mut(usize::from(channel)) {
            *keys = [0; 128];
        }
    }

    pub fn reset(&mut self) {
        self.clear();
        self.counters = Counters::default();
        self.next_serial = 0;
    }

    /// The fret held on each course by a note that still owns it, for the solver.
    pub fn held(&self) -> [Option<u8>; MAX_COURSES] {
        let mut held = [None; MAX_COURSES];
        for entry in self.entries().filter(|e| !e.stolen && e.course != UNASSIGNED) {
            if let Some(slot) = held.get_mut(usize::from(entry.course.0)) {
                *slot = Some(entry.stop_frets);
            }
        }
        held
    }

    /// Pays owed releases, and says whether any was paid.
    /// * A MIDI release that found no stored entry pays exactly one for its channel and key.
    /// * A selector without an ID addresses every matching voice, so it pays every owed
    ///   release it covers, whether or not stored entries matched as well.
    /// * A selector with an ID pays nothing: an ID that is not stored proves no ownership,
    ///   and paying an anonymous debt with it would let that debt's own late release reach a
    ///   later note.
    ///
    /// Quarantined keys stay quarantined.
    fn absorb(&mut self, target: NoteTarget, released: usize) -> bool {
        let payable = |owed: u8| owed > 0 && owed < UNMATCHED_LIMIT;
        match target {
            NoteTarget::Oldest { channel, key } => {
                let owed = &mut self.owed[usize::from(channel)][usize::from(key)];
                let pay = released == 0 && payable(*owed);
                if pay {
                    *owed -= 1;
                }
                pay
            }
            NoteTarget::Matching { channel, key, note_id: None } => {
                let mut any = false;
                for (c, keys) in self.owed.iter_mut().enumerate() {
                    for (k, owed) in keys.iter_mut().enumerate() {
                        if channel.is_none_or(|v| usize::from(v) == c)
                            && key.is_none_or(|v| usize::from(v) == k)
                            && payable(*owed)
                        {
                            *owed = 0;
                            any = true;
                        }
                    }
                }
                any
            }
            NoteTarget::Matching { note_id: Some(_), .. } => false,
        }
    }
}
