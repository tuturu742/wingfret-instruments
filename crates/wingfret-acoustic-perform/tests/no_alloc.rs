//! The performance layer must not allocate or free while it works. A counting allocator
//! watches one thread.
#![allow(unsafe_code)] // Only to install the counting allocator for this test binary.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    static EVENTS: Cell<u32> = const { Cell::new(0) };
}

struct Counting;

fn note() {
    // `try_with`: the allocator also runs while thread-locals are torn down.
    let _ = WATCHING.try_with(|w| {
        if w.get() {
            let _ = EVENTS.try_with(|e| e.set(e.get() + 1));
        }
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        note();
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note();
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn solver_does_not_allocate() {
    use wingfret_acoustic_def::{CourseDef, MAX_COURSES, MemberDef};
    use wingfret_acoustic_perform::solver::{Request, Solver};
    let member = |open_midi| MemberDef {
        open_midi,
        scale_length_m: 0.648,
        linear_density_kg_per_m: 0.001,
        diameter_m: 0.0004,
        wound: false,
        detune_cents: 0.0,
        t60_low_s: 4.0,
        t60_high_s: 1.0,
        loss_corner_hz: 1500.0,
        inharmonicity: 0.0,
        intonation_cents: 0.0,
        pluck_offset_m: 0.0,
    };
    let def = wingfret_acoustic_def::AcousticDef {
        piezo_trim_db: 0.0,
        tight_timing: false,
        hf_radiation_gain: 0.0,
        hf_radiation_corner_hz: 2000.0,
        courses: (0..6)
            .map(|i| CourseDef {
                members: [i, 0],
                count: 1,
                primary_member: 0,
                first_fret: 0,
                last_fret: 20,
            })
            .collect(),
        members: [40, 45, 50, 55, 59, 64].map(member).to_vec(),
        modes: Vec::new(),
    };
    let solver = Solver::new(&def);
    let requests = [41, 48, 53, 57, 60, 65].map(|key| Request { key, course: None });
    let mut out = [None; MAX_COURSES];
    WATCHING.with(|w| w.set(true));
    let board = wingfret_acoustic_perform::solver::Board::default();
    let placed = solver.solve(&board, &requests, &mut out);
    WATCHING.with(|w| w.set(false));
    assert_eq!(EVENTS.with(Cell::get), 0, "allocations or frees during solve");
    assert_eq!(placed, 6);
}

#[test]
fn ledger_and_pairs_do_not_allocate() {
    use wingfret_acoustic_def::{
        CourseDef, CourseIndex, MAX_COURSES, MemberDef, Note, NoteTarget, Stroke,
    };
    use wingfret_acoustic_perform::ledger::{Entry, LEDGER_CAPACITY, Ledger};
    use wingfret_acoustic_perform::pairs::{Pairs, Strike};
    let member = MemberDef {
        open_midi: 52,
        scale_length_m: 0.635,
        linear_density_kg_per_m: 0.001,
        diameter_m: 0.0004,
        wound: false,
        detune_cents: 0.0,
        t60_low_s: 4.0,
        t60_high_s: 1.0,
        loss_corner_hz: 1500.0,
        inharmonicity: 0.0,
        intonation_cents: 0.0,
        pluck_offset_m: 0.0,
    };
    let def = wingfret_acoustic_def::AcousticDef {
        piezo_trim_db: 0.0,
        tight_timing: false,
        hf_radiation_gain: 0.0,
        hf_radiation_corner_hz: 2000.0,
        courses: vec![CourseDef {
            members: [0, 1],
            count: 2,
            primary_member: 1,
            first_fret: 0,
            last_fret: 20,
        }],
        members: vec![member; 2],
        modes: Vec::new(),
    };
    let mut pairs = Pairs::new(&def);
    let mut ledger = Ledger::new();
    let blank = Entry {
        note: Note { channel: 0, key: 0, note_id: None },
        course: CourseIndex(0),
        stop_frets: 0,
        generation: 0,
        stolen: false,
        velocity: 0,
        requested: None,
        gesture: wingfret_acoustic_def::Gesture::Pick,
        serial: 0,
    };
    let mut released = [blank; LEDGER_CAPACITY];
    let mut due = [Strike { course: CourseIndex(0), member: 0, generation: 0, at: 0 }; MAX_COURSES];

    WATCHING.with(|w| w.set(true));
    let mut sounded = 0;
    for i in 0..200u64 {
        let note = Note { channel: 0, key: (i % 70) as u8, note_id: None };
        let attack = pairs.attack(CourseIndex(0), i * 10, 96, Stroke::Down, false).unwrap();
        let _ = ledger.admit(Entry { note, generation: attack.generation, ..blank });
        sounded += pairs.take_due(i * 10, &mut due);
        if i % 3 == 0 {
            ledger.release(note.into(), &mut released);
            pairs.release(CourseIndex(0), attack.generation, true, None);
        }
    }
    ledger.release(NoteTarget::ALL, &mut released);
    pairs.cancel_all();
    WATCHING.with(|w| w.set(false));
    assert_eq!(EVENTS.with(Cell::get), 0, "allocations or frees in the ledger or pair scheduler");
    assert!(ledger.counters().rejected_full > 0, "the overflow path ran");
    assert_eq!(sounded, 0, "each attack replaced the pending partner before it was due");
}
