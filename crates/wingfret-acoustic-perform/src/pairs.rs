//! Paired-course timing (A4): which member sounds first, when its partner is
//! due, and what cancels a partner that has not sounded yet (decision D14).
//!
//! Pure state, no allocation, sample-clock times. It issues no bank calls; the engine turns
//! [`Strike`]s into retake, stop and excite calls. Rules, from the Acoustic brief:
//! * each attack takes a new generation; one pending partner per course, tagged with it;
//! * a new attack on a course replaces its pending partner (only the new one can fire);
//! * a damping release in direct mode cancels the pending partner, unless the pedal of its
//!   channel holds it; then it completes, or is cancelled when that channel's pedal lifts;
//! * a release with no damping (`release_mute` = 0) always lets the pair complete;
//! * partners of a triggered stroke complete regardless of release;
//! * choke, transport jump and reset always cancel;
//! * a release that names an older generation is ignored (late release after a steal).
//!
//! The engine must apply host events at a sample before calling [`Pairs::take_due`] for it.
//! Partners due on one sample come out in the order of their attacks. The engine issues the
//! attacks of one stroke in physical stroke order, so their partners follow it too (an upstroke
//! sounds the highest course's partner first); unrelated attacks keep host order.
//! Counters saturate.

use wingfret_acoustic_def::{AcousticDef, CourseIndex, MAX_COURSES, Stroke};

/// One member to excite, now or when due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strike {
    pub course: CourseIndex,
    pub member: u8,
    pub generation: u64,
    /// Sample-clock time at which it sounds.
    pub at: u64,
}

/// What an attack does now. `second` is set only when the pair spacing is zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attack {
    pub generation: u64,
    pub first: Strike,
    pub second: Option<Strike>,
    /// A partner of an earlier attack was pending and will not sound.
    pub replaced_pending: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub partners_sounded: u32,
    pub partners_cancelled: u32,
    pub stale_releases: u32,
    /// Partners taken after their due time: the engine rendered past `next_due`.
    pub partners_late: u32,
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    strike: Strike,
    /// Triggered strokes complete regardless of release.
    protected: bool,
    /// Released with damping under this channel's pedal: cancel when that pedal lifts.
    cancel_at_pedal_up: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct Pairs {
    courses: usize,
    members: [[u8; 2]; MAX_COURSES],
    count: [u8; MAX_COURSES],
    generation: [u64; MAX_COURSES],
    pending: [Option<Pending>; MAX_COURSES],
    next_generation: u64,
    counters: Counters,
}

impl Pairs {
    pub fn new(def: &AcousticDef) -> Self {
        let mut p = Self {
            courses: def.courses.len().min(MAX_COURSES),
            members: [[0; 2]; MAX_COURSES],
            count: [0; MAX_COURSES],
            generation: [0; MAX_COURSES],
            pending: [None; MAX_COURSES],
            next_generation: 1,
            counters: Counters::default(),
        };
        for (c, course) in def.courses.iter().take(MAX_COURSES).enumerate() {
            p.members[c] = course.members;
            p.count[c] = course.count.clamp(1, 2);
        }
        p
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Generation of the latest attack on `course`; zero before the first.
    pub fn generation(&self, course: CourseIndex) -> u64 {
        self.generation.get(usize::from(course.0)).copied().unwrap_or(0)
    }

    /// Starts an attack on `course` at `now`. A downstroke sounds `members[0]` first, an
    /// upstroke `members[1]`. `triggered` marks a strum stroke, whose partner always completes.
    /// Returns `None` for a course the instrument does not have.
    pub fn attack(
        &mut self,
        course: CourseIndex,
        now: u64,
        pair_samples: u32,
        stroke: Stroke,
        triggered: bool,
    ) -> Option<Attack> {
        let c = usize::from(course.0);
        if c >= self.courses {
            return None;
        }
        let generation = self.next_generation;
        self.next_generation += 1;
        self.generation[c] = generation;
        let replaced_pending = self.pending[c].take().is_some();
        if replaced_pending {
            bump(&mut self.counters.partners_cancelled);
        }

        let paired = self.count[c] == 2;
        let lead = usize::from(paired && stroke == Stroke::Up);
        let strike =
            |slot: usize, at| Strike { course, member: self.members[c][slot], generation, at };
        let first = strike(lead, now);
        let mut second = None;
        if paired {
            let partner = strike(1 - lead, now + u64::from(pair_samples));
            if pair_samples == 0 {
                second = Some(partner);
                bump(&mut self.counters.partners_sounded);
            } else {
                self.pending[c] = Some(Pending {
                    strike: partner,
                    protected: triggered,
                    cancel_at_pedal_up: None,
                });
            }
        }
        Some(Attack { generation, first, second, replaced_pending })
    }

    /// A note-off for the attack `generation` on `course`. `damping` is `release_mute > 0`.
    /// `pedal` is the note's channel if that channel's sustain pedal is down.
    pub fn release(
        &mut self,
        course: CourseIndex,
        generation: u64,
        damping: bool,
        pedal: Option<u8>,
    ) {
        let c = usize::from(course.0);
        if c >= self.courses {
            return;
        }
        if self.generation[c] != generation {
            bump(&mut self.counters.stale_releases);
            return;
        }
        let Some(pending) = &mut self.pending[c] else { return };
        if pending.protected || !damping {
            return;
        }
        match pedal {
            Some(channel) => pending.cancel_at_pedal_up = Some(channel),
            None => self.cancel(c),
        }
    }

    /// Sustain released on `channel`: partners whose note ended under that pedal no longer
    /// sound. Partners held by another channel's pedal are untouched.
    pub fn pedal_up(&mut self, channel: u8) {
        for c in 0..self.courses {
            if self.pending[c].is_some_and(|p| p.cancel_at_pedal_up == Some(channel)) {
                self.cancel(c);
            }
        }
    }

    /// Choke or explicit mute of one course: always cancels, pedal or not.
    /// The partner on `course` that is still waiting to sound, with its due time.
    pub fn pending(&self, course: CourseIndex) -> Option<Strike> {
        self.pending.get(usize::from(course.0)).copied().flatten().map(|p| p.strike)
    }

    /// Whether a partner on `course` is still waiting to sound.
    pub fn is_pending(&self, course: CourseIndex) -> bool {
        self.pending.get(usize::from(course.0)).is_some_and(Option::is_some)
    }

    pub fn choke(&mut self, course: CourseIndex) {
        if usize::from(course.0) < self.courses {
            self.cancel(usize::from(course.0));
        }
    }

    /// Transport jump or panic: nothing pending may sound afterwards. Not for CC123, which
    /// respects the pedal and goes through [`Self::release`] per note.
    pub fn cancel_all(&mut self) {
        for c in 0..self.courses {
            self.cancel(c);
        }
    }

    /// As [`Self::cancel_all`], and forgets generations and counters.
    pub fn reset(&mut self) {
        self.pending = [None; MAX_COURSES];
        self.generation = [0; MAX_COURSES];
        self.next_generation = 1;
        self.counters = Counters::default();
    }

    /// The earliest time a partner is due, so the engine can cut its span there.
    pub fn next_due(&self) -> Option<u64> {
        self.pending.iter().flatten().map(|p| p.strike.at).min()
    }

    /// Removes and returns the partners due at or before `now`, earliest first and, on one
    /// sample, in the order of their attacks. Returns how many were written to `out`.
    pub fn take_due(&mut self, now: u64, out: &mut [Strike; MAX_COURSES]) -> usize {
        let mut n = 0;
        for c in 0..self.courses {
            if let Some(p) = self.pending[c]
                && p.strike.at <= now
            {
                out[n] = p.strike;
                n += 1;
                if p.strike.at < now {
                    bump(&mut self.counters.partners_late);
                }
                self.pending[c] = None;
                bump(&mut self.counters.partners_sounded);
            }
        }
        out[..n].sort_unstable_by_key(|s| (s.at, s.generation));
        n
    }

    fn cancel(&mut self, c: usize) {
        if self.pending[c].take().is_some() {
            bump(&mut self.counters.partners_cancelled);
        }
    }
}

fn bump(counter: &mut u32) {
    *counter = counter.saturating_add(1);
}
