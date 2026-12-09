//! Offline rendering of timed bank events.

use wingfret_core::{
    BankOutput, Capacity, Damping, Excitation, Glide, InstrumentDef, Stop, StringBank, Taps,
    WaveguideBank,
};

/// One timed control event for the string bank. Strings are 0-based here (0 = highest string).
#[derive(Debug, Clone, PartialEq)]
pub enum BankEvent {
    Pluck { string: usize, position_m: f32, velocity: f32 },
    Stop { string: usize, fret: f32, glide_ms: f32 },
    Bend { string: usize, semitones: f32, glide_ms: f32 },
    Damp { string: usize, amount: f32 },
    IdleMute { string: usize, muted: bool },
    Capo { fret: f32 },
}

/// What signal to write out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Signal {
    /// Sum of string displacement at the tap.
    Displacement,
    /// Sum of string velocity at the tap (what a magnetic pickup responds to).
    #[default]
    Velocity,
    /// Bridge force.
    Bridge,
}

#[derive(Debug, Clone)]
pub struct RenderSpec {
    pub sample_rate: f32,
    pub duration_s: f32,
    pub tap_m: f32,
    pub signal: Signal,
    pub reference_hz: f32,
    pub block: usize,
}

impl Default for RenderSpec {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            duration_s: 2.0,
            tap_m: 0.1,
            signal: Signal::Velocity,
            reference_hz: 440.0,
            block: 256,
        }
    }
}

fn apply(bank: &mut WaveguideBank, e: &BankEvent) {
    match *e {
        BankEvent::Pluck { string, position_m, velocity } => {
            bank.excite(string, &Excitation::pick(position_m, velocity))
        }
        BankEvent::Stop { string, fret, glide_ms } => {
            bank.set_stop(string, Stop::fret(fret), Glide::ms(glide_ms))
        }
        BankEvent::Bend { string, semitones, glide_ms } => {
            bank.set_tension(string, (semitones / 12.0).exp2(), Glide::ms(glide_ms))
        }
        BankEvent::Damp { string, amount } => bank.damp(string, &Damping { amount }),
        BankEvent::IdleMute { string, muted } => bank.set_idle_damping(string, muted),
        BankEvent::Capo { fret } => bank.set_capo(fret),
    }
}

/// Render events (time in seconds, sorted or not) to a mono signal. Events are sample-accurate.
pub fn render(inst: &InstrumentDef, events: &[(f32, BankEvent)], spec: &RenderSpec) -> Vec<f32> {
    let caps = Capacity::standard(spec.block);
    let mut bank = WaveguideBank::new();
    bank.prepare(spec.sample_rate, &caps);
    bank.set_reference_pitch(spec.reference_hz);
    bank.set_instrument(inst);
    let mut out = BankOutput::new(&caps);
    let taps = Taps::single(spec.tap_m);
    let total = (spec.duration_s * spec.sample_rate).round() as usize;
    let mut evs: Vec<(usize, &BankEvent)> = events
        .iter()
        .map(|(t, e)| (((*t).max(0.0) * spec.sample_rate).round() as usize, e))
        .collect();
    evs.sort_by_key(|(i, _)| *i);
    let mut next = 0;
    let n = bank.string_count();
    let mut result = Vec::with_capacity(total);
    let mut prev = [0.0f32; wingfret_core::MAX_STRINGS];
    let mut pos = 0;
    while pos < total {
        while next < evs.len() && evs[next].0 <= pos {
            apply(&mut bank, evs[next].1);
            next += 1;
        }
        let until = if next < evs.len() { evs[next].0.min(total) } else { total };
        let frames = (until - pos).min(spec.block).max(1);
        bank.process(&taps, &mut out, frames);
        for i in 0..frames {
            let v = match spec.signal {
                Signal::Bridge => out.bridge()[i],
                Signal::Displacement => (0..n).map(|s| out.tap(s, 0)[i]).sum(),
                Signal::Velocity => {
                    let mut acc = 0.0;
                    for (s, p) in prev.iter_mut().enumerate().take(n) {
                        let y = out.tap(s, 0)[i];
                        acc += (y - *p) * spec.sample_rate * 1e-3;
                        *p = y;
                    }
                    acc
                }
            };
            result.push(v);
        }
        pos += frames;
    }
    result
}
