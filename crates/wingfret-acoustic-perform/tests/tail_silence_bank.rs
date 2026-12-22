//! Real-bank Engine silence, snapshot, subnormal, and block-size invariance across decaying tails.

use std::f64::consts::PI;
use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, BodyMode, Control, Controls, CourseIndex, Gesture, Main, Note,
    NoteTarget, OutputBuses, RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_models::steel6;
use wingfret_acoustic_perform::engine::Engine;

const FS: f32 = 48_000.0;

fn coupled_steel6() -> AcousticDef {
    let mut def = steel6();
    def.hf_radiation_gain = 0.25;
    def.hf_radiation_corner_hz = 1200.0;
    def.modes = [
        (100.0, 0.045, 30.0),
        (195.0, 0.080, 24.0),
        (380.0, 0.022, 35.0),
        (520.0, 0.009, 36.0),
        (600.0, 0.010, 40.0),
        (750.0, 0.007, 38.0),
    ]
    .into_iter()
    .map(|(f, y, q): (f64, f64, f64)| BodyMode {
        frequency_hz: f,
        q,
        effective_mass_kg: q / (2.0 * PI * f * y),
        radiation_monopole: 0.7,
        radiation_dipole: 0.3,
        radiation_axis_deg: 90.0,
    })
    .collect();
    def.validate(440.0).unwrap();
    def
}

fn note_on(key: u8, course: u8) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: Note { channel: 0, key, note_id: None },
        velocity: 0.8,
        course: Some(CourseIndex(course)),
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    }
}

fn note_off(key: u8) -> AcousticEvent {
    AcousticEvent::NoteOff { target: NoteTarget::Oldest { channel: 0, key }, velocity: 0.0 }
}

#[test]
fn engine_audio_silence_and_snapshot_match_across_block_sizes_through_tail() {
    let def = coupled_steel6();
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 0.5);
    controls.set(Control::ReleaseMute, 1.0);

    let events: Vec<(usize, AcousticEvent)> = vec![
        (0, note_on(40, 0)),
        (230, note_on(45, 1)),
        (460, note_on(50, 2)),
        (690, note_on(55, 3)),
        (920, note_on(59, 4)),
        (1150, note_on(64, 5)),
        (24_000, note_off(40)),
        (24_000, note_off(45)),
        (24_000, note_off(50)),
        (24_000, note_off(55)),
        (24_000, note_off(59)),
        (24_000, note_off(64)),
        // Re-excite after full damped silence.
        (168_000, note_on(55, 3)),
    ];
    let total = 192_000usize;
    let checkpoints = [24_000usize, 48_000, 96_000, 144_000, 168_000, 192_000];

    let render = |blocks: &[usize]| {
        let max_blk = *blocks.iter().max().unwrap();
        let mut engine: Engine<AcousticBank, AcousticTransducers> =
            Engine::prepare(&def, FS, max_blk, controls, 67).unwrap();
        let (mut l, mut r) = (vec![0.0f32; total], vec![0.0f32; total]);
        let (mut ml, mut mr) = (vec![0.0f32; total], vec![0.0f32; total]);
        let mut p = vec![0.0f32; total];
        let mut cp_silent = Vec::new();
        let mut cp_snap = Vec::new();
        let mut t = 0usize;
        let mut bi = 0usize;
        let mut cpi = 0usize;
        let mut ev_i = 0usize;

        while t < total {
            let next_cp = if cpi < checkpoints.len() { checkpoints[cpi] } else { total };
            let step = blocks[bi % blocks.len()].min(next_cp - t).max(1);
            bi += 1;
            let end = t + step;
            let mut block_events = Vec::new();
            while ev_i < events.len() && events[ev_i].0 < end {
                block_events.push(Timed {
                    offset_samples: (events[ev_i].0 - t) as u32,
                    event: events[ev_i].1,
                });
                ev_i += 1;
            }
            engine
                .render(
                    Transport::default(),
                    &[],
                    &block_events,
                    OutputBuses {
                        main: Main::Stereo(&mut l[t..end], &mut r[t..end]),
                        mic: Some((&mut ml[t..end], &mut mr[t..end])),
                        piezo: Some(&mut p[t..end]),
                    },
                )
                .unwrap();
            t = end;
            if cpi < checkpoints.len() && t == checkpoints[cpi] {
                cp_silent.push(engine.is_silent());
                cp_snap.push(engine.snapshot());
                cpi += 1;
            }
        }
        (l, r, ml, mr, p, cp_silent, cp_snap)
    };

    let (rl, rr, rml, rmr, rp, ref_silent, ref_snap) = render(&[128]);
    assert!(!ref_silent[0], "engine must be active while chord sounds");
    assert!(ref_silent[3], "engine must reach silence during damped tail");
    assert!(ref_silent[4], "engine must remain silent right before re-excitation");
    assert!(!ref_silent[5], "engine must wake cleanly on re-excitation");

    for (bus, buf) in
        [("main L", &rl), ("main R", &rr), ("mic L", &rml), ("mic R", &rmr), ("piezo", &rp)]
    {
        let sub = buf.iter().filter(|x| x.is_subnormal()).count();
        assert_eq!(sub, 0, "{bus}: found {sub} subnormal f32 samples");
    }

    for sched in [&[17usize][..], &[31], &[512], &[13, 128, 5, 64, 29, 256, 1, 77]] {
        let (l, r, ml, mr, p, silent, snap) = render(sched);
        assert_eq!(l, rl, "main L differed for schedule {sched:?}");
        assert_eq!(r, rr, "main R differed for schedule {sched:?}");
        assert_eq!(ml, rml, "mic L differed for schedule {sched:?}");
        assert_eq!(mr, rmr, "mic R differed for schedule {sched:?}");
        assert_eq!(p, rp, "piezo differed for schedule {sched:?}");
        assert_eq!(silent, ref_silent, "engine.is_silent differed for schedule {sched:?}");
        assert_eq!(snap, ref_snap, "engine.snapshot differed for schedule {sched:?}");
    }
}
