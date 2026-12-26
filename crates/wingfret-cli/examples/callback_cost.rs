//! Offline electric engine timing worker for scripts/callback-cost.py.
//! No clocks, measurements or file I/O are added to the engine.
use serde_json::{Value, json};
use std::time::Instant;
use wingfret_perform::{Engine, EngineSettings, InputEvent};

#[derive(Clone, Copy)]
struct Event {
    sample: usize,
    input: InputEvent,
}

fn callback(engine: &mut Engine, buffer: &mut [f32], start: usize, events: &mut &[Event]) {
    while let Some(event) = events.first() {
        if event.sample >= start + buffer.len() {
            break;
        }
        assert!(engine.queue((event.sample - start) as u32, event.input), "event queue full");
        *events = &events[1..];
    }
    engine.render(buffer);
}

fn summarize(ns: &mut [u64], rate: usize, frames: usize) -> Value {
    ns.sort_unstable();
    let n = ns.len();
    let misses =
        ns.iter().filter(|&&t| t as u128 * rate as u128 >= frames as u128 * 1_000_000_000).count();
    json!({
        "callbacks": n,
        "median_us": (ns[(n-1)/2] as f64 + ns[n/2] as f64) / 2000.,
        "p99_us": ns[(99*n).div_ceil(100)-1] as f64 / 1000.,
        "max_us": ns[n-1] as f64 / 1000.,
        "missed_deadlines": misses,
    })
}

fn timing(ns: &mut [u64], rate: usize, frames: usize) -> Value {
    // Capture startup before either summary sorts its input.
    let first = summarize(&mut ns[..1], rate, frames);
    let steady = summarize(&mut ns[1..], rate, frames);
    let mut full = summarize(ns, rate, frames);
    full["first_callback_us"] = first["max_us"].clone();
    full["first_callback_missed"] = json!(first["missed_deadlines"] == 1);
    full["steady_state"] = steady;
    full
}

fn switches() -> Option<u64> {
    std::fs::read_to_string("/proc/thread-self/status")
        .ok()?
        .lines()
        .find_map(|s| s.strip_prefix("nonvoluntary_ctxt_switches:"))?
        .trim()
        .parse()
        .ok()
}

fn run(engine: &mut Engine, mut events: &[Event], frames: usize, seconds: usize) -> Value {
    let rate = engine.sample_rate() as usize;
    let mut buffer = vec![0.; frames];
    let mut times = vec![0_u64; seconds * rate / frames];
    let mut voices = 0;
    let mut peak = 0.0_f32;
    let mut checksum = 0xcbf29ce484222325_u64;
    let before = switches();
    for (i, time) in times.iter_mut().enumerate() {
        let start = Instant::now();
        callback(engine, &mut buffer, i * frames, &mut events);
        *time = start.elapsed().as_nanos() as u64;
        for &sample in &buffer {
            assert!(sample.is_finite(), "non-finite output");
            peak = peak.max(sample.abs());
            for byte in sample.to_bits().to_le_bytes() {
                checksum = (checksum ^ u64::from(byte)).wrapping_mul(0x100000001b3);
            }
        }
        voices = voices.max(engine.view().frets.iter().flatten().count());
    }
    let preemptions = switches().zip(before).map(|(end, start)| end - start);
    assert!(peak > 0. && voices == engine.string_count(), "silent fixture or missing held strings");
    let mut result = timing(&mut times, rate, frames);
    result["involuntary_context_switches"] = json!(preemptions);
    result["audio_fnv1a64"] = json!(format!("{checksum:016x}"));
    result["peak"] = json!(peak);
    result["max_voices"] = json!(voices);
    result["latency_samples"] = json!(engine.latency_samples());
    result
}

fn fixture(root: &std::path::Path, model: &str, rate: usize) -> (impl Fn() -> Engine, Vec<Event>) {
    assert!(matches!(model, "wren" | "noctule" | "vesper"));
    let path = format!("fixtures/electric/a0a/{model}-sustain.events.jsonl");
    let text = std::fs::read_to_string(root.join(path)).unwrap();
    let mut rows = text.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let header = rows.next().unwrap();
    let instrument = format!("instruments/{model}.toml");
    assert_eq!(header["instrument"], instrument);
    assert_eq!(header["rate_hz"], 48000);
    assert_eq!(header["block_frames"], 128);
    assert_eq!(header["duration_samples"], 2880000);
    assert_eq!(header["seed"], 1);
    let inst = wingfret_instrument::load(&root.join(instrument)).unwrap().def;
    let keys: Vec<_> = inst.strings.iter().rev().map(|s| s.note as u8).collect();
    assert_eq!(header["strings_open_midi"], json!(keys));
    let bass = model == "vesper";
    let mut settings = EngineSettings { pitch_glide: 1., string_beating: 1., ..Default::default() };
    settings.performer.keyswitches = false;
    if bass {
        settings.plucking = wingfret_perform::Plucking::Fingers;
        settings.pick_position_m = 0.14;
        settings.pickups.selector = wingfret_core::pickup::Selector::Middle;
    }
    // This worker only measures the fixed waveguide DI preset. Refuse fixture drift.
    assert_eq!(
        header["engine_settings"],
        json!({
            "string_model":"waveguide","pitch_glide":1.0,"string_beating":1.0,"noise":0.5,
            "fret_buzz":0.0,"humanize":0.0,"humanize_seed":1,"lookahead_ms":0.0,"piezo_mix":0.0,
            "reference_hz":440.0,"capo":0.0,"plucking":if bass {"fingers"} else {"pick"},
            "pick_position_m":if bass {0.14} else {0.09},"pick_hardness":0.7,
            "pickup_selector":if bass {"middle"} else {"bridge"},"release_mute":0.85,
            "idle_mute":true,"damping":0.0,"heavy_strings":false,"fretless":false,
            "keyswitches":false,"strum_mode":"off"
        })
    );
    // reset() preserves the clock and does not restart all sources of variation.
    let new_engine = move || {
        let mut engine = Engine::new(inst.clone(), rate as f32);
        engine.set_settings(&settings);
        engine
    };
    let mut events = Vec::new();
    for (i, row) in rows.enumerate() {
        let t = row["t"].as_u64().unwrap() as usize;
        assert!(t < 2880000);
        let input = if i == 0 {
            assert_eq!(row, json!({"t":0,"event":"cc","channel":0,"cc":64,"value":1.0}));
            InputEvent::Cc { channel: 0, cc: 64, value: 1. }
        } else {
            let string = (i - 1) % keys.len();
            let stroke = (i - 1) / keys.len();
            // The base grid is 48 kHz, with 4.8 ms between strings.
            assert_eq!(t, stroke * 12_000 + (string * 1152 + 2) / 5);
            let key = keys[string];
            assert_eq!(row, json!({"t":t,"event":"note_on","channel":0,"key":key,"velocity":1.0}));
            InputEvent::NoteOn { channel: 0, key, velocity: 1., voice_id: None }
        };
        events.push(Event { sample: t * (rate / 48000), input });
    }
    assert_eq!(events.len(), 1 + 240 * keys.len());
    assert!(events.is_sorted_by_key(|e| e.sample));
    (new_engine, events)
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let rate = args[2].parse().unwrap();
    let frames = match rate {
        48000 => 128,
        96000 => 32,
        _ => panic!("unsupported rate"),
    };
    let (new_engine, events) = fixture(std::path::Path::new("."), &args[1], rate);
    let mut warmup = new_engine();
    let seed = warmup.settings().humanize_seed;
    run(&mut warmup, &events, frames, 10);
    drop(warmup);
    let mut runs = Vec::new();
    for _ in 0..5 {
        runs.push(run(&mut new_engine(), &events, frames, 60));
    }
    assert!(
        runs.iter().all(|r| r["audio_fnv1a64"] == runs[0]["audio_fnv1a64"]),
        "inconsistent render output"
    );
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let peak_kib: usize = status
        .lines()
        .find_map(|s| s.strip_prefix("VmHWM:"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    println!("{}", json!({"runs":runs,"peak_rss_kib":peak_kib,"seed":seed}));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixtures_reach_all_strings_at_both_rates() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for model in ["wren", "vesper", "noctule"] {
            for (rate, frames) in [(48000, 128), (96000, 32)] {
                let (new_engine, events) = fixture(&root, model, rate);
                let r = run(&mut new_engine(), &events, frames, 1);
                assert_eq!(r["callbacks"], rate / frames);
                assert_eq!(r["latency_samples"], 0);
                assert_eq!(events[2].sample, 230 * (rate / 48000));
            }
        }
    }
    #[test]
    fn startup_is_separate_and_still_counts_in_full_window() {
        let r = timing(&mut [450000, 90000, 333334, 30000], 96000, 32);
        assert_eq!(r["first_callback_us"], 450.0);
        assert_eq!(r["first_callback_missed"], true);
        assert_eq!(r["missed_deadlines"], 2);
        assert_eq!(r["steady_state"]["callbacks"], 3);
        assert_eq!(r["steady_state"]["missed_deadlines"], 1);
        assert_eq!(r["steady_state"]["max_us"], 333.334);
        assert_eq!(r["steady_state"]["median_us"], 90.0);
        let r = timing(&mut [10000, 500000], 96000, 32);
        assert_eq!(r["first_callback_missed"], false);
        assert_eq!(r["steady_state"]["missed_deadlines"], 1);
    }

    #[test]
    fn statistics_include_exact_deadline_and_use_nearest_rank() {
        let mut times: Vec<_> = (1..=100).rev().map(|n| n * 10000).collect();
        let stats = summarize(&mut times, 48000, 48);
        assert_eq!(stats["median_us"], 505.0);
        assert_eq!(stats["p99_us"], 990.0);
        assert_eq!(stats["max_us"], 1000.0);
        assert_eq!(stats["missed_deadlines"], 1);
        assert_eq!(summarize(&mut [333333, 333334], 96000, 32)["missed_deadlines"], 1);
    }
}
