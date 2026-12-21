//! Note ledger against the cases the Acoustic brief names.

use wingfret_acoustic_def::{CourseIndex, Note, NoteTarget};
use wingfret_acoustic_perform::ledger::{
    Entry, LEDGER_CAPACITY, Ledger, Rejected, UNMATCHED_LIMIT,
};

fn note(channel: u8, key: u8, note_id: Option<i32>) -> Note {
    Note { channel, key, note_id }
}

fn entry(n: Note, course: u8, generation: u64) -> Entry {
    Entry {
        note: n,
        course: CourseIndex(course),
        stop_frets: 3,
        generation,
        stolen: false,
        velocity: 0,
        requested: None,
        gesture: wingfret_acoustic_def::Gesture::Pick,
        serial: 0,
    }
}

/// Releases `target` and returns (generation, stolen) of what came out, oldest first.
fn release(l: &mut Ledger, target: NoteTarget) -> Vec<(u64, bool)> {
    let mut out = [entry(note(0, 0, None), 0, 0); LEDGER_CAPACITY];
    let n = l.release(target, &mut out);
    out[..n].iter().map(|e| (e.generation, e.stolen)).collect()
}

fn fill(l: &mut Ledger) {
    // 64 different keys on channel 1, all on course 5, each taking it from the one before.
    for i in 0..LEDGER_CAPACITY as u8 {
        l.admit(entry(note(1, i, None), 5, 1000 + u64::from(i))).unwrap();
    }
}

#[test]
fn midi_releases_consume_the_oldest_matching_key() {
    let mut l = Ledger::new();
    let k = note(0, 64, None);
    l.admit(entry(k, 5, 1)).unwrap();
    l.admit(entry(note(0, 60, None), 1, 2)).unwrap();
    l.admit(entry(k, 4, 3)).unwrap(); // the same key again, on another course
    l.admit(entry(note(3, 64, None), 3, 4)).unwrap(); // the same key on another channel
    assert_eq!(release(&mut l, k.into()), [(1, false)]);
    assert_eq!(release(&mut l, k.into()), [(3, false)]);
    assert_eq!(l.len(), 2);
    // A third release of that key finds nothing and is counted, not misapplied.
    assert_eq!(release(&mut l, k.into()), []);
    assert_eq!(l.counters().unmatched_releases, 1);
    assert_eq!(l.entries().map(|e| e.generation).collect::<Vec<_>>(), [2, 4]);
}

#[test]
fn a_host_id_releases_exactly_its_note_and_never_falls_back() {
    let mut l = Ledger::new();
    l.admit(entry(note(0, 64, Some(7)), 5, 1)).unwrap();
    l.admit(entry(note(0, 64, Some(8)), 4, 2)).unwrap();
    // ID 9 was never stored: the two notes on that key stay.
    assert_eq!(release(&mut l, note(0, 64, Some(9)).into()), []);
    assert_eq!(l.len(), 2);
    assert_eq!(release(&mut l, note(0, 64, Some(8)).into()), [(2, false)]);
    // ID alone, wildcard channel and key.
    let by_id = NoteTarget::Matching { channel: None, key: None, note_id: Some(7) };
    assert_eq!(release(&mut l, by_id), [(1, false)]);
    assert!(l.is_empty());
}

#[test]
fn a_wildcard_releases_every_match_oldest_first() {
    let mut l = Ledger::new();
    l.admit(entry(note(0, 64, None), 5, 1)).unwrap();
    l.admit(entry(note(2, 64, Some(1)), 4, 2)).unwrap();
    l.admit(entry(note(2, 60, None), 1, 3)).unwrap();
    let channel_2 = NoteTarget::Matching { channel: Some(2), key: None, note_id: None };
    assert_eq!(release(&mut l, channel_2), [(2, false), (3, false)]);
    l.admit(entry(note(9, 1, None), 0, 4)).unwrap();
    assert_eq!(release(&mut l, NoteTarget::ALL), [(1, false), (4, false)]);
    assert!(l.is_empty());
    // Invalid targets release nothing.
    assert_eq!(release(&mut l, NoteTarget::Oldest { channel: 16, key: 0 }), []);
}

/// Brief: late release after a same-key steal.
#[test]
fn a_stolen_entry_waits_for_its_release_and_is_reported_as_stolen() {
    let mut l = Ledger::new();
    let k = note(0, 64, None);
    l.admit(entry(k, 5, 1)).unwrap();
    assert_eq!(l.held()[5], Some(3));
    // The same key again takes the same course: the first entry is stolen, not removed.
    l.admit(Entry { stop_frets: 7, ..entry(k, 5, 2) }).unwrap();
    assert_eq!((l.len(), l.counters().stolen), (2, 1));
    assert_eq!(l.held()[5], Some(7));
    // First release: the old note. The engine must not damp course 5 for it.
    assert_eq!(release(&mut l, k.into()), [(1, true)]);
    assert_eq!(l.held()[5], Some(7));
    // Second release: the note that owns the course.
    assert_eq!(release(&mut l, k.into()), [(2, false)]);
    assert_eq!(l.held(), [None; 6]);
    // A different key on the course steals just the same.
    l.admit(entry(note(0, 65, None), 2, 3)).unwrap();
    l.admit(entry(note(0, 67, None), 2, 4)).unwrap();
    assert_eq!(release(&mut l, note(0, 65, None).into()), [(3, true)]);
}

/// Brief: on saturation reject new attacks, never evict, refuse the key until drained.
#[test]
fn a_full_ledger_rejects_and_the_key_refuses_until_its_releases_drain() {
    let mut l = Ledger::new();
    fill(&mut l);
    let k = note(0, 64, None);
    assert_eq!(l.admit(entry(k, 0, 1)), Err(Rejected::Full));
    assert_eq!((l.len(), l.owed(0, 64)), (LEDGER_CAPACITY, 1));
    assert_eq!(l.entries().next().unwrap().generation, 1000, "nothing was evicted");
    // Space appears, but the key still owes a release: refused, and now owes two.
    // (The filler notes share course 5, so all but the last are marked stolen.)
    assert_eq!(release(&mut l, note(1, 0, None).into()), [(1000, true)]);
    assert_eq!(l.check(k), Err(Rejected::Draining));
    assert_eq!(l.admit(entry(k, 0, 2)), Err(Rejected::Draining));
    assert_eq!(l.owed(0, 64), 2);
    // Another key is not affected.
    l.admit(entry(note(0, 65, None), 0, 3)).unwrap();
    // The two owed releases drain; neither is counted as unmatched or touches another note.
    assert_eq!(release(&mut l, k.into()), []);
    assert_eq!(release(&mut l, k.into()), []);
    assert_eq!((l.owed(0, 64), l.counters().unmatched_releases), (0, 0));
    assert_eq!(l.len(), LEDGER_CAPACITY);
    // Drained and with room, the key plays again.
    release(&mut l, note(1, 1, None).into());
    l.admit(entry(k, 0, 4)).unwrap();
    let c = l.counters();
    assert_eq!((c.rejected_full, c.rejected_draining, c.rejected_quarantined), (1, 1, 0));
}

#[test]
fn a_stored_note_is_released_before_an_owed_release_on_its_key() {
    let mut l = Ledger::new();
    let k = note(0, 64, None);
    l.admit(entry(k, 0, 1)).unwrap(); // sounding
    for i in 0..(LEDGER_CAPACITY as u8 - 1) {
        l.admit(entry(note(1, i, None), 5, 100)).unwrap();
    }
    assert_eq!(l.admit(entry(k, 0, 2)), Err(Rejected::Full)); // rejected, owes one
    // Releases arrive in attack order: the first belongs to the sounding note.
    assert_eq!(release(&mut l, k.into()), [(1, false)]);
    assert_eq!(l.owed(0, 64), 1);
    assert_eq!(release(&mut l, k.into()), []);
    assert_eq!(l.owed(0, 64), 0);
}

/// Brief: saturated counters quarantine that key until reset, panic or CC123.
#[test]
fn a_saturated_key_is_quarantined_until_the_ledger_is_cleared() {
    let mut l = Ledger::new();
    fill(&mut l);
    let k = note(0, 64, None);
    for _ in 0..UNMATCHED_LIMIT {
        assert!(l.admit(entry(k, 0, 1)).is_err());
    }
    assert!(l.is_quarantined(0, 64));
    assert_eq!(l.check(k), Err(Rejected::Quarantined));
    // Releases, however many, do not lift it: the count is no longer trustworthy.
    for _ in 0..600 {
        release(&mut l, k.into());
    }
    assert!(l.is_quarantined(0, 64));
    assert_eq!(l.admit(entry(k, 0, 2)), Err(Rejected::Quarantined));
    // Neither does an all-notes selector; only clear does.
    release(&mut l, NoteTarget::ALL);
    assert!(l.is_empty() && l.is_quarantined(0, 64));
    let mut shown = [(0, 0); 4];
    assert_eq!(l.quarantined(&mut shown), 1);
    assert_eq!(shown[0], (0, 64));
    l.clear();
    assert!(!l.is_quarantined(0, 64));
    l.admit(entry(k, 0, 3)).unwrap();
    assert!(l.counters().rejected_full > 0, "clear keeps the counters");
    l.reset();
    assert_eq!(l.counters(), Default::default());
}

#[test]
fn a_wildcard_pays_off_the_owed_releases_it_covers() {
    let mut l = Ledger::new();
    fill(&mut l);
    for key in [60, 64] {
        assert!(l.admit(entry(note(0, key, None), 0, 1)).is_err());
    }
    assert!(l.admit(entry(note(2, 64, None), 0, 1)).is_err());
    // Channel 0, any key: both owed releases on channel 0 go, channel 2 keeps its own.
    let channel_0 = NoteTarget::Matching { channel: Some(0), key: None, note_id: None };
    assert_eq!(release(&mut l, channel_0), []);
    assert_eq!((l.owed(0, 60), l.owed(0, 64), l.owed(2, 64)), (0, 0, 1));
    assert_eq!(l.counters().unmatched_releases, 0);
    // Invalid notes are refused without owing anything.
    assert_eq!(l.admit(entry(note(16, 0, None), 0, 1)), Err(Rejected::Invalid));
    assert_eq!(l.admit(entry(note(0, 0, Some(-1)), 0, 1)), Err(Rejected::Invalid));
}

/// Codex's test, kept under its name.
#[test]
fn codex_all_releases_stored_and_rejected() {
    let mut l = Ledger::new();
    fill(&mut l);
    let k = note(0, 64, None);
    assert_eq!(l.admit(entry(k, 1, 1)), Err(Rejected::Full));
    assert_eq!(release(&mut l, NoteTarget::ALL).len(), 64);
    assert_eq!(l.owed(0, 64), 0);
    assert_eq!(l.check(k), Ok(()));
}

/// Codex's test, kept under its name.
#[test]
fn codex_key_wildcard_drains_all_rejections() {
    let mut l = Ledger::new();
    fill(&mut l);
    let k = note(0, 64, None);
    assert_eq!(l.admit(entry(k, 1, 1)), Err(Rejected::Full));
    assert_eq!(l.admit(entry(k, 1, 2)), Err(Rejected::Draining));
    release(&mut l, NoteTarget::Matching { channel: Some(0), key: Some(64), note_id: None });
    assert_eq!(l.owed(0, 64), 0);
}

/// Codex's test, kept under its name.
#[test]
fn codex_stale_id_cannot_pay_midi_debt() {
    let mut l = Ledger::new();
    fill(&mut l);
    let k = note(0, 64, None);
    assert_eq!(l.admit(entry(k, 1, 1)), Err(Rejected::Full));
    release(&mut l, note(1, 0, None).into());
    release(&mut l, note(0, 64, Some(999)).into());
    assert_eq!(l.check(k), Err(Rejected::Draining));
}

/// GLM's probe at 2a55a75: reject indexed the owed table with an unchecked channel and key.
#[test]
fn glm_reject_ignores_an_invalid_note_whatever_the_reason() {
    let mut l = Ledger::new();
    for bad in [note(200, 64, None), note(0, 200, None), note(0, 64, Some(-5))] {
        for why in [Rejected::Full, Rejected::Draining, Rejected::Quarantined, Rejected::Invalid] {
            l.reject(bad, why);
        }
    }
    assert_eq!(l.counters(), Default::default());
    assert_eq!(l.owed(200, 64), 0);
}

/// A rejected attack with a host ID owes nothing: its release cannot name another note.
#[test]
fn a_rejected_attack_with_a_host_id_leaves_no_debt() {
    let mut l = Ledger::new();
    fill(&mut l);
    let k = note(0, 64, Some(7));
    assert_eq!(l.admit(entry(k, 1, 1)), Err(Rejected::Full));
    assert_eq!((l.owed(0, 64), l.counters().rejected_full), (0, 1));
    // Its release finds nothing and is counted; the key is free as soon as there is room.
    assert_eq!(release(&mut l, k.into()), []);
    assert_eq!(l.counters().unmatched_releases, 1);
    release(&mut l, note(1, 0, None).into());
    l.admit(entry(k, 1, 2)).unwrap();
}

#[test]
fn keys_that_owe_a_release_are_listed_for_the_snapshot() {
    let mut l = Ledger::new();
    fill(&mut l);
    let mut out = [(0u8, 0u8, 0u8); 8];
    assert_eq!(l.owing(&mut out), 0);
    // Two refused attacks on one key, one on another channel's key.
    assert!(l.admit(entry(note(0, 64, None), 0, 1)).is_err());
    assert!(l.admit(entry(note(0, 64, None), 0, 2)).is_err());
    assert!(l.admit(entry(note(3, 10, None), 0, 3)).is_err());
    assert_eq!(l.owing(&mut out), 2);
    assert_eq!(out[..2], [(0, 64, 2), (3, 10, 1)]);
    // Too small a buffer reports what fits; a paid debt leaves the list.
    assert_eq!(l.owing(&mut out[..1]), 1);
    release(&mut l, note(3, 10, None).into());
    assert_eq!(l.owing(&mut out), 1);
    assert_eq!(out[0], (0, 64, 2));
}
