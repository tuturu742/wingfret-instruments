//! Every instrument plays at the same DI level with its entry's defaults: a single note at
//! velocity 0.8 peaks at `TARGET_NOTE_PEAK_DBFS` (median over two notes per string).

use wingfret_cli::analysis::peak;
use wingfret_core::output::TARGET_NOTE_PEAK_DBFS;
use wingfret_instrument::InstrumentDef;
use wingfret_perform::{Engine, EngineSettings, InputEvent};

fn load(name: &str) -> InstrumentDef {
    let path = format!("{}/../../instruments/{name}.toml", env!("CARGO_MANIFEST_DIR"));
    wingfret_instrument::load(std::path::Path::new(&path)).unwrap().def
}

#[test]
fn every_instrument_plays_at_the_di_level() {
    let mut wrong = Vec::new();
    for name in
        ["wren", "kestrel", "noctule", "tawny", "vesper", "swift", "rook", "linnet", "serotine"]
    {
        let inst = load(name);
        let mut st = EngineSettings::default();
        // Keyswitches out of the way of the low strings (Kestrel, Noctule and the basses).
        st.performer.keyswitch_base = 0;
        if inst.kind == wingfret_instrument::Kind::Bass {
            // The Bass entry's defaults.
            st.plucking = wingfret_perform::Plucking::Fingers;
            st.pick_position_m = 0.14;
            st.pickups.selector = wingfret_core::pickup::Selector::Middle;
        }
        let mut peaks = Vec::new();
        let mut pw = 0.0f64;
        let mut n = 0usize;
        for sd in &inst.strings {
            for up in [3u8, 7] {
                let mut e = Engine::new(inst.clone(), 48_000.0);
                e.set_settings(&st);
                e.handle(InputEvent::NoteOn {
                    channel: 0,
                    key: sd.note as u8 + up,
                    velocity: 0.8,
                    voice_id: None,
                });
                let mut b = vec![0.0f32; 48_000];
                e.render(&mut b);
                peaks.push(20.0 * peak(&b).log10());
                pw += b.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
                n += b.len();
            }
        }
        peaks.sort_by(f32::total_cmp);
        let med = peaks[peaks.len() / 2];
        eprintln!(
            "{name}: median note peak {med:.1} dBFS, mean power {:.1} dB",
            10.0 * (pw / n as f64).log10()
        );
        let off = med - TARGET_NOTE_PEAK_DBFS;
        if off.abs() > 1.5 {
            wrong.push(format!("{name}: notes peak {off:+.1} dB from the DI level"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("; "));
}
