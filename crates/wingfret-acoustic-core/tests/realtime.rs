//! Real-time safety: `AcousticBank::render_port` and all control setters must never allocate,
//! deallocate or reallocate on the audio thread.

// Counting global allocator forwards unchanged to `System`.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticExcitation, AcousticExcitationKind, AcousticTermination,
    AcousticVoiceBank, BodyKnock, BodyMode, BridgePortOutput, CourseDef, Glide, Main, MemberDef,
    MicControls, OutputBuses, Transducers,
};

struct Counting;

thread_local! {
    static WATCH: Cell<bool> = const { Cell::new(false) };
}
static HEAP_OPS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if WATCH.with(|w| w.get()) {
            HEAP_OPS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if WATCH.with(|w| w.get()) {
            HEAP_OPS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if WATCH.with(|w| w.get()) {
            HEAP_OPS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn sample_def() -> AcousticDef {
    let members: Vec<MemberDef> = [40u8, 45, 50, 55, 59, 64]
        .into_iter()
        .enumerate()
        .map(|(i, midi)| MemberDef {
            open_midi: midi,
            scale_length_m: 0.648,
            linear_density_kg_per_m: 0.0068 / (1.55f64).powi(i as i32),
            diameter_m: 0.0013 - 0.00018 * i as f64,
            wound: i < 4,
            detune_cents: 0.0,
            t60_low_s: 12.0,
            t60_high_s: 2.0,
            loss_corner_hz: 1400.0,
            inharmonicity: 4.0e-5,
            intonation_cents: 0.0,
            pluck_offset_m: 0.0,
        })
        .collect();
    let courses: Vec<CourseDef> = (0..6u8)
        .map(|i| CourseDef {
            members: [i, 0],
            count: 1,
            primary_member: 0,
            first_fret: 0,
            last_fret: 20,
        })
        .collect();
    let modes = vec![
        BodyMode {
            frequency_hz: 102.0,
            q: 14.0,
            effective_mass_kg: 0.25,
            radiation_monopole: 0.8,
            radiation_dipole: 0.1,
            radiation_axis_deg: 0.0,
        },
        BodyMode {
            frequency_hz: 195.0,
            q: 22.0,
            effective_mass_kg: 0.12,
            radiation_monopole: 0.7,
            radiation_dipole: 0.3,
            radiation_axis_deg: 90.0,
        },
    ];
    AcousticDef {
        tight_timing: false,
        velocity_exponent: 1.0,
        velocity_hardness: 0.0,
        velocity_contact_octaves: 0.0,
        excitation_impedance_ref_kg_per_s: 0.55,
        excitation_length_exponent: 0.5,
        piezo_trim_db: 0.0,
        hf_radiation_gain: 0.25,
        hf_radiation_corner_hz: 2000.0,
        courses,
        members,
        modes,
    }
}

#[test]
fn acoustic_bank_audio_path_has_zero_heap_ops() {
    let def = sample_def();
    let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
    let mut port = [BridgePortOutput::default(); 128];
    let pluck = AcousticExcitation {
        position_m: 0.12,
        strength: 0.85,
        kind: AcousticExcitationKind::Pick { stiffness: 0.6 },
        contact_ms: 1.0,
        upstroke: false,
    };

    HEAP_OPS.store(0, Ordering::SeqCst);
    WATCH.with(|w| w.set(true));

    bank.set_reference_hz(442.0);
    for s in 0..6u8 {
        bank.set_stop(s, 3.0, AcousticTermination::HardFret, Glide { samples: 16, stepped: false });
        bank.set_wave_speed_ratio(s, 1.02, Glide { samples: 16, stepped: false });
        bank.set_damping(s, 0.1);
        bank.set_palm_mute(s, 0.2, 0.02);
        bank.touch_harmonic(s, 0.5, 0.6, 40.0);
        bank.excite(s, &pluck);
    }
    bank.body_knock(&BodyKnock { seed: 7, strength: 0.6, brightness: 0.5 });
    for i in 0..20 {
        bank.render_port(&mut port);
        if i == 10 {
            for s in 0..6u8 {
                bank.retake(s, 8.0);
                bank.excite(s, &pluck);
            }
        }
        let _ = bank.member_level(0);
        let _ = bank.vibrating_length_m(0);
        let _ = bank.is_silent();
    }
    for frames in [128, 128, 12, 1] {
        for s in 0..6 {
            bank.retake(s, 8.0);
            bank.excite(s, &pluck);
        }
        bank.render_port(&mut port[..frames]);
    }
    bank.reset();
    bank.render_port(&mut port);

    WATCH.with(|w| w.set(false));
    let ops = HEAP_OPS.load(Ordering::SeqCst);
    assert_eq!(ops, 0, "detected {ops} heap alloc/dealloc/realloc ops on the audio path");
}

#[test]
fn acoustic_transducers_audio_path_has_zero_heap_ops() {
    let def = sample_def();
    let mut tr = AcousticTransducers::prepare(&def, 48_000.0, 128).unwrap();
    let port = [BridgePortOutput {
        saddle_force_n: 0.4,
        active_modes: 2,
        mode_velocities_mps: [0.02, 0.03, 0.0, 0.0, 0.0, 0.0],
    }; 128];
    let (mut l, mut r, mut ml, mut mr, mut p) =
        ([0.0f32; 128], [0.0f32; 128], [0.0f32; 128], [0.0f32; 128], [0.0f32; 128]);
    let mut ctl = MicControls {
        mic_distance_m: 0.35,
        mic_angle_deg: 20.0,
        width: 0.4,
        piezo_mix: 0.5,
        gain_db: -6.0,
    };

    HEAP_OPS.store(0, Ordering::SeqCst);
    WATCH.with(|w| w.set(true));

    tr.knock_noise(&BodyKnock { seed: 67, strength: 0.8, brightness: 0.5 });
    for i in 0..30 {
        ctl.mic_distance_m = 0.10 + (i as f32 / 30.0) * 1.9;
        ctl.mic_angle_deg = -45.0 + (i as f32) * 3.0;
        tr.process(
            &port,
            &ctl,
            OutputBuses {
                main: Main::Stereo(&mut l, &mut r),
                mic: Some((&mut ml, &mut mr)),
                piezo: Some(&mut p),
            },
        );
        let _ = tr.is_silent();
    }
    tr.reset();

    WATCH.with(|w| w.set(false));
    let ops = HEAP_OPS.load(Ordering::SeqCst);
    assert_eq!(ops, 0, "detected {ops} heap alloc/dealloc/realloc ops in transducers");
}

#[test]
fn acoustic_bank_excite_handles_nonfinite_stiffness_without_panic_or_alloc() {
    let def = sample_def();
    let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
    let mut port = [BridgePortOutput::default(); 128];

    HEAP_OPS.store(0, Ordering::SeqCst);
    WATCH.with(|w| w.set(true));

    for (member, stiffness) in
        [(0u8, f32::NAN), (1, f32::INFINITY), (2, f32::NEG_INFINITY), (3, -0.5), (4, 2.0)]
    {
        bank.excite(
            member,
            &AcousticExcitation {
                position_m: 0.12,
                strength: 1.0,
                kind: AcousticExcitationKind::Pick { stiffness },
                contact_ms: 1.0,
                upstroke: false,
            },
        );
    }
    // Also exercise combined non-finite position/contact with non-finite stiffness.
    bank.excite(
        5,
        &AcousticExcitation {
            position_m: f32::NAN,
            strength: 1.0,
            kind: AcousticExcitationKind::Pick { stiffness: f32::NAN },
            contact_ms: f32::NAN,
            upstroke: false,
        },
    );

    let mut peak = 0.0f32;
    for _ in 0..8 {
        bank.render_port(&mut port);
        for frame in &port {
            assert!(frame.saddle_force_n.is_finite());
            peak = peak.max(frame.saddle_force_n.abs());
            for &v in &frame.mode_velocities_mps {
                assert!(v.is_finite());
            }
        }
    }

    WATCH.with(|w| w.set(false));
    let ops = HEAP_OPS.load(Ordering::SeqCst);
    assert_eq!(ops, 0, "detected {ops} heap alloc/dealloc/realloc ops on non-finite excite");
    assert!(peak > 1e-4, "fallback excitation should produce audible finite saddle force");
}
