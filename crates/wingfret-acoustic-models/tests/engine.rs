//! The definitions in the real bank and transducers. With no body, every model is on a rigid
//! bridge: the strings sound on the piezo bus and nothing reaches the microphone bus.

mod common;

use common::models;
use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticExcitation, AcousticExcitationKind, AcousticVoiceBank, BridgePortOutput,
    Main, MicControls, OutputBuses, Transducers,
};

const BLOCK: usize = 128;

#[test]
fn every_model_prepares_in_the_bank_and_the_transducers_at_every_rate() {
    for (name, model) in models() {
        for rate_hz in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0] {
            let bank = AcousticBank::prepare(&model, rate_hz, BLOCK)
                .unwrap_or_else(|e| panic!("{name} bank at {rate_hz} Hz: {e:?}"));
            assert_eq!(bank.member_count(), model.members.len(), "{name}");
            AcousticTransducers::prepare(&model, rate_hz, BLOCK)
                .unwrap_or_else(|e| panic!("{name} transducers at {rate_hz} Hz: {e:?}"));
            let note = pluck(&model, rate_hz, 0);
            assert!(note.piezo > 0.0 && note.saddle_force_n > 0.0, "{name} at {rate_hz} Hz");
        }
        for rate_hz in [44_099.0, 192_001.0, 384_000.0] {
            assert!(AcousticBank::prepare(&model, rate_hz, BLOCK).is_err(), "{name} at {rate_hz}");
            assert!(
                AcousticTransducers::prepare(&model, rate_hz, BLOCK).is_err(),
                "{name} at {rate_hz}"
            );
        }
    }
}

/// Peak of the microphone stem, of the piezo stem and of the saddle force over one second
/// after one pick stroke on `member` at unity gain. Fails on any sample that is not finite.
struct Pluck {
    mic: f32,
    piezo: f32,
    saddle_force_n: f32,
    /// The bank's level of the member when the second is over.
    level_after: f32,
}

fn pluck(def: &AcousticDef, rate_hz: f32, member: u8) -> Pluck {
    let mut bank = AcousticBank::prepare(def, rate_hz, BLOCK).expect("the bank prepares");
    let mut transducers =
        AcousticTransducers::prepare(def, rate_hz, BLOCK).expect("the transducers prepare");
    bank.excite(
        member,
        &AcousticExcitation {
            position_m: 0.12,
            strength: 1.0,
            kind: AcousticExcitationKind::Pick { stiffness: 0.45 },
            contact_ms: 1.0,
            upstroke: false,
        },
    );
    let controls = MicControls {
        mic_distance_m: 0.35,
        mic_angle_deg: 20.0,
        width: 0.4,
        piezo_mix: 1.0,
        gain_db: 0.0,
    };
    let mut pluck = Pluck { mic: 0.0, piezo: 0.0, saddle_force_n: 0.0, level_after: 0.0 };
    let (mut l, mut r, mut mic_l, mut mic_r, mut piezo, mut port) = (
        [0.0f32; BLOCK],
        [0.0f32; BLOCK],
        [0.0f32; BLOCK],
        [0.0f32; BLOCK],
        [0.0f32; BLOCK],
        [BridgePortOutput::default(); BLOCK],
    );
    for _ in 0..rate_hz as usize / BLOCK {
        port.fill(BridgePortOutput::default());
        bank.render_port(&mut port);
        transducers.process(
            &port,
            &controls,
            OutputBuses {
                main: Main::Stereo(&mut l, &mut r),
                mic: Some((&mut mic_l, &mut mic_r)),
                piezo: Some(&mut piezo),
            },
        );
        for i in 0..BLOCK {
            for x in [l[i], r[i], mic_l[i], mic_r[i], piezo[i], port[i].saddle_force_n] {
                assert!(x.is_finite(), "a sample is not finite: {x}");
            }
            pluck.mic = pluck.mic.max(mic_l[i].abs()).max(mic_r[i].abs());
            pluck.piezo = pluck.piezo.max(piezo[i].abs());
            pluck.saddle_force_n = pluck.saddle_force_n.max(port[i].saddle_force_n.abs());
        }
    }
    pluck.level_after = bank.member_level(member);
    pluck
}

fn dbfs(linear: f32) -> f32 {
    20.0 * linear.max(1e-12).log10()
}

#[test]
fn every_member_sounds_on_the_piezo_and_nothing_reaches_the_microphone() {
    for (name, model) in models() {
        for member in 0..model.members.len() as u8 {
            let p = pluck(&model, 48_000.0, member);
            // Audible, and below full scale at unity gain for one string.
            assert!(
                (-40.0..0.0).contains(&dbfs(p.piezo)) && p.saddle_force_n > 0.0,
                "{name} member {member}: piezo peak {} dBFS, saddle force {} N",
                dbfs(p.piezo),
                p.saddle_force_n
            );
            assert_eq!(p.mic, 0.0, "{name} member {member}: the microphone bus is not silent");
            assert!(p.level_after > 0.0, "{name} member {member} is not ringing after one second");
        }
    }
}

fn measure_fundamental_hz(samples: &[f64], fs: f64, expected_hz: f64) -> f64 {
    use std::f64::consts::PI;
    let n = samples.len();
    let mag2 = |f_hz: f64| -> f64 {
        let w = 2.0 * PI * f_hz / fs;
        let (mut re, mut im) = (0.0, 0.0);
        let denom = (n - 1).max(1) as f64;
        for (i, &x) in samples.iter().enumerate() {
            let win = 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos());
            let (s, c) = (w * i as f64).sin_cos();
            re += x * win * c;
            im -= x * win * s;
        }
        re * re + im * im
    };
    let lo = expected_hz * 2.0f64.powf(-10.0 / 1200.0);
    let hi = expected_hz * 2.0f64.powf(10.0 / 1200.0);
    let steps = 40;
    let mut best_f = expected_hz;
    let mut best_m = -1.0;
    for k in 0..=steps {
        let f = lo + (hi - lo) * (k as f64 / steps as f64);
        let m = mag2(f);
        if m > best_m {
            best_m = m;
            best_f = f;
        }
    }
    let half = (hi - lo) / steps as f64;
    let (mut a, mut b) = ((best_f - half).max(lo), (best_f + half).min(hi));
    let phi = 0.618_033_988_75;
    for _ in 0..22 {
        let x1 = b - phi * (b - a);
        let x2 = a + phi * (b - a);
        if mag2(x1) > mag2(x2) {
            b = x2;
        } else {
            a = x1;
        }
    }
    0.5 * (a + b)
}

#[test]
fn steel12_members_render_at_intended_tuned_pitch_and_zero_detune_hits_concert() {
    let fs = 48_000.0f32;
    let def = wingfret_acoustic_models::steel12();
    let mut zeroed = def.clone();
    for m in &mut zeroed.members {
        m.detune_cents = 0.0;
    }

    let render_hz = |model: &AcousticDef, member: u8, expected_hz: f64| -> f64 {
        let mut bank = AcousticBank::prepare(model, fs, BLOCK).unwrap();
        bank.excite(
            member,
            &AcousticExcitation {
                position_m: 0.12,
                strength: 0.8,
                kind: AcousticExcitationKind::Pick { stiffness: 0.45 },
                contact_ms: 1.0,
                upstroke: false,
            },
        );
        let n_tot = 24_000usize;
        let mut port = [BridgePortOutput::default(); BLOCK];
        let mut sig = Vec::with_capacity(n_tot + BLOCK);
        while sig.len() < n_tot {
            bank.render_port(&mut port);
            sig.extend(port.iter().map(|p| f64::from(p.saddle_force_n)));
        }
        measure_fundamental_hz(&sig[4800..n_tot], f64::from(fs), expected_hz)
    };

    for (idx, m) in def.members.iter().enumerate() {
        let concert_hz = 440.0 * 2.0f64.powf((f64::from(m.open_midi) - 69.0) / 12.0);
        let intended_hz = concert_hz * 2.0f64.powf(m.detune_cents / 1200.0);

        let got_tuned = render_hz(&def, idx as u8, intended_hz);
        let err_tuned = 1200.0 * (got_tuned / intended_hz).log2();
        assert!(
            err_tuned.abs() <= 0.10,
            "steel12 member {idx} (detune {:+.1} c): rendered {err_tuned:+.3} c from intended pitch",
            m.detune_cents
        );

        let got_zero = render_hz(&zeroed, idx as u8, concert_hz);
        let err_zero = 1200.0 * (got_zero / concert_hz).log2();
        assert!(
            err_zero.abs() <= 0.10,
            "steel12 member {idx} zeroed: rendered {err_zero:+.3} c from concert pitch"
        );
    }
}
