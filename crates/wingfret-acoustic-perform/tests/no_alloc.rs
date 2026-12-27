//! The performance layer must not allocate or free while it works. A counting allocator
//! watches one thread.
#![allow(unsafe_code)] // Only to install the counting allocator for this test binary.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use wingfret_acoustic_def::{AcousticDef, Main, OutputBuses, Timed};
use wingfret_acoustic_perform::fake::{FakeBank, FakeTransducers};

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
        velocity_exponent: 1.0,
        velocity_hardness: 0.0,
        velocity_contact_octaves: 0.0,
        excitation_impedance_ref_kg_per_s: 0.0,
        excitation_length_exponent: 0.0,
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
    let requests =
        [41, 48, 53, 57, 60, 65].map(|key| Request { key, course: None, harmonic: false });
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
        velocity_exponent: 1.0,
        velocity_hardness: 0.0,
        velocity_contact_octaves: 0.0,
        excitation_impedance_ref_kg_per_s: 0.0,
        excitation_length_exponent: 0.0,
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

/// transport jump, a full ledger, events on the block boundary, panic and reset.
#[test]
fn engine_render_neither_allocates_nor_frees() {
    use wingfret_acoustic_def::{
        AcousticEvent, Control, ControlChange, Controls, CourseDef, Gesture, MemberDef, Note,
        NoteTarget, RenderHarness, Stroke, Transport,
    };
    use wingfret_acoustic_perform::engine::Engine;

    let opens: [[u8; 2]; 6] = [[52, 40], [57, 45], [62, 50], [67, 55], [59, 59], [64, 64]];
    let primary = [1, 1, 1, 1, 0, 0];
    let mut members = Vec::new();
    let mut courses = Vec::new();
    for (c, pair) in opens.iter().enumerate() {
        for &open_midi in pair {
            members.push(MemberDef {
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
            });
        }
        courses.push(CourseDef {
            members: [2 * c as u8, 2 * c as u8 + 1],
            count: 2,
            primary_member: primary[c],
            first_fret: 0,
            last_fret: 20,
        });
    }
    let def = AcousticDef {
        // Not neutral, so the power path is inside the allocation check.
        velocity_exponent: 1.62,
        // Slopes on, so the brightness arithmetic runs under the allocation guard.
        velocity_hardness: 0.3,
        velocity_contact_octaves: 3.0,
        excitation_impedance_ref_kg_per_s: 0.55,
        excitation_length_exponent: 0.5,
        piezo_trim_db: 0.0,
        tight_timing: false,
        hf_radiation_gain: 0.0,
        hf_radiation_corner_hz: 2000.0,
        courses,
        members,
        modes: vec![],
    };
    let on = |key: u8, channel: u8| AcousticEvent::NoteOn {
        note: Note { channel, key, note_id: None },
        velocity: 0.8,
        course: None,
        stroke: if key.is_multiple_of(2) { Stroke::Down } else { Stroke::Up },
        gesture: Gesture::Pick,
    };
    let off = |key: u8, channel: u8| AcousticEvent::NoteOff {
        target: NoteTarget::Oldest { channel, key },
        velocity: 0.0,
    };
    let cc = |cc: u8, value: u8| AcousticEvent::Cc { channel: 0, cc, value };
    let at = |offset_samples: u32, event| Timed { offset_samples, event };
    let chord = [40u8, 47, 52, 56, 59, 64];

    // Block A, direct: a chord, the pedal, a knock, repeats, releases, chokes, boundary events.
    let mut a = vec![at(0, cc(64, 127))];
    a.extend(chord.iter().map(|&k| at(0, on(k, 0))));
    a.push(at(5, AcousticEvent::BodyKnock { strength: 0.5, brightness: 0.5 }));
    a.extend(chord.iter().map(|&k| at(20, off(k, 0))));
    a.extend(chord.iter().map(|&k| at(40, on(k, 0))));
    // Bend, tuning past the pitch clamp, and pressure on held notes.
    let held = NoteTarget::Oldest { channel: 0, key: 52 };
    a.push(at(42, AcousticEvent::Bend { channel: 0, amount: 0.7 }));
    a.push(at(43, AcousticEvent::NoteTuning { target: held, semitones: 40.0 }));
    a.push(at(44, AcousticEvent::Pressure { target: held, amount: 0.4 }));
    a.push(at(45, AcousticEvent::Bend { channel: 0, amount: 0.0 }));
    a.push(at(50, AcousticEvent::Choke { target: NoteTarget::Oldest { channel: 0, key: 64 } }));
    a.push(at(60, cc(120, 0)));
    // Harmonics: one that an open string can sound and one that none can.
    for key in [52u8, 53] {
        a.push(at(
            62,
            AcousticEvent::NoteOn {
                note: Note { channel: 3, key, note_id: None },
                velocity: 0.7,
                course: None,
                stroke: Stroke::Down,
                gesture: Gesture::Harmonic,
            },
        ));
    }
    // More attacks than the ledger holds, then a wildcard release, then keys on the boundary.
    a.extend((0..80u32).map(|i| at(70 + i, on(45 + (i % 20) as u8, 1))));
    a.push(at(200, AcousticEvent::Cc { channel: 1, cc: 123, value: 0 }));
    a.push(at(210, AcousticEvent::Strum { stroke: Stroke::Down })); // unsupported in direct mode
    a.extend(chord.iter().map(|&k| at(256, on(k, 0))));
    // Block B, triggered: held targets, strokes, a release during the sweep, sound-off, panic.
    let mut b: Vec<_> = chord.iter().map(|&k| at(0, on(k, 2))).collect();
    b.push(at(0, on(64, 2)));
    b.push(at(1, AcousticEvent::Strum { stroke: Stroke::Down }));
    b.push(at(30, off(64, 2)));
    b.push(at(100, AcousticEvent::Strum { stroke: Stroke::Up }));
    b.push(at(150, AcousticEvent::Cc { channel: 2, cc: 120, value: 0 }));
    b.push(at(200, AcousticEvent::Panic));
    let change = |control, target| Timed {
        offset_samples: 0,
        event: ControlChange { control, target, duration_samples: 0 },
    };
    let to_triggered = [change(Control::StrumMode, 1.0), change(Control::Capo, 2.0)];
    // Ramps that outlast the block, one of them replaced while it runs.
    let ramp = |control, target, duration_samples| Timed {
        offset_samples: 0,
        event: ControlChange { control, target, duration_samples },
    };
    let to_direct = [
        change(Control::StrumMode, 0.0),
        change(Control::ReferenceHz, 432.0),
        change(Control::Capo, 0.0),
        ramp(Control::GainDb, -12.0, 700),
        // The palm goes down over a ramp, so every grid step sends it to every string.
        ramp(Control::PalmMute, 0.8, 300),
        ramp(Control::ReferenceHz, 440.0, 333),
        ramp(Control::PluckPosM, 0.05, 90),
    ];

    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    controls.set(Control::Variation, 1.0);
    let mut e: Engine<FakeBank, FakeTransducers> =
        Engine::prepare(&def, 48_000.0, 256, controls, 7).unwrap();
    let (mut l, mut right, mut piezo) = ([0.0_f32; 256], [0.0_f32; 256], [0.0_f32; 256]);

    WATCHING.with(|w| w.set(true));
    for round in 0..3 {
        for (changes, events, jump) in
            [(&to_direct[..], &a[..], false), (&to_triggered[..], &b[..], round == 1)]
        {
            let out = OutputBuses {
                main: Main::Stereo(&mut l, &mut right),
                mic: None,
                piezo: Some(&mut piezo),
            };
            let transport = Transport { jump, ..Transport::default() };
            e.render(transport, changes, events, out).unwrap();
        }
        // Silent blocks so partners and the stroke's later courses fall due.
        for _ in 0..8 {
            let out =
                OutputBuses { main: Main::Stereo(&mut l, &mut right), mic: None, piezo: None };
            e.render(Transport::default(), &[], &[], out).unwrap();
        }
        let _ = (e.counters(), e.diagnostics(), e.is_silent(), e.latency_samples());
        e.render_discard(Transport::default(), &to_direct, &a, 513).unwrap();
        // The display snapshot is taken on the audio thread after a block.
        std::hint::black_box(e.snapshot());
        if round == 1 {
            e.reset();
        }
    }
    WATCHING.with(|w| w.set(false));

    assert!(e.diagnostics().refused > 0, "the full-ledger path ran");
    assert!(e.diagnostics().unsupported > 0, "the unsupported-event path ran");
    assert!(e.pairs().counters().partners_sounded > 0, "partners fell due");
    assert!(!e.bank().log_overflowed, "the fake's log stayed inside its reserved space");
    assert_eq!(EVENTS.with(Cell::get), 0, "allocations or frees during render");
}
