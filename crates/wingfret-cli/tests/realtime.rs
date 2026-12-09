//! Real-time safety: the engine must not allocate while rendering or handling events.

// The counting allocator is the one place unsafe code is needed: it forwards to the system
// allocator unchanged.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use wingfret_perform::{Engine, EngineSettings, InputEvent, InputMode};

struct Counting;

thread_local! {
    static WATCH: Cell<bool> = const { Cell::new(false) };
}
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if WATCH.with(|w| w.get()) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if WATCH.with(|w| w.get()) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn engine_does_not_allocate_on_the_audio_path() {
    let inst =
        wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def;
    let mut e = Engine::new(inst, 48_000.0);
    let mut buf = vec![0.0f32; 512];
    let mut alt = EngineSettings::default();
    alt.performer.mode = InputMode::Mpe;
    alt.pickups.selector = wingfret_core::pickup::Selector::Neck;
    alt.output.tilt_db = 3.0;
    alt.string_detune_cents[2] = 10.0;
    alt.capo = 2.0;

    WATCH.with(|w| w.set(true));
    for round in 0..50u8 {
        let key = 40 + (round % 30);
        e.handle(InputEvent::NoteOn { channel: 1 + round % 4, key, velocity: 0.9, voice_id: None });
        e.handle(InputEvent::PitchBend { channel: 1 + round % 4, value: 0.3 });
        e.handle(InputEvent::Cc {
            channel: 0,
            cc: 64,
            value: if round % 7 == 0 { 1.0 } else { 0.0 },
        });
        e.render(&mut buf);
        if round == 20 {
            e.set_settings(&alt);
        }
        e.handle(InputEvent::NoteOff { channel: 1 + round % 4, key, voice_id: None });
        e.render(&mut buf);
    }
    // M2 and M3 paths: queued chords across blocks, keyswitches, legato, slides, palm mute, vibrato,
    // transport jumps, hand lock.
    let mut m3 = EngineSettings { humanize: 1.0, fret_buzz: 1.0, noise: 1.0, ..Default::default() };
    m3.performer.bend_open_strings = true;
    e.set_settings(&m3);
    e.set_transport(Some((0.0, 24_000.0)));
    let on = |key| InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None };
    let off = |key| InputEvent::NoteOff { channel: 0, key, voice_id: None };
    for round in 0..20u32 {
        for (i, k) in [48u8, 52, 55, 60, 64].into_iter().enumerate() {
            e.queue(round * 7 + i as u32 * 300, on(k));
        }
        // Every articulation keyswitch (normal .. tap).
        e.queue(10, on(24 + (round % 10) as u8));
        e.queue(20, InputEvent::Cc { channel: 0, cc: 1, value: (round % 3) as f32 * 0.5 });
        e.queue(30, InputEvent::Cc { channel: 0, cc: 4, value: (round % 2) as f32 });
        e.render(&mut buf);
        e.render(&mut buf);
        for k in [48u8, 52, 55, 60, 64] {
            e.queue(0, off(k));
        }
        e.queue(5, on(57));
        e.queue(4000, on(59));
        e.queue(8000, off(59));
        e.queue(9000, off(57));
        for _ in 0..25 {
            e.render(&mut buf);
        }
        e.set_hand_lock(if round % 2 == 0 { Some(7.0) } else { None });
        e.queue(50_000, on(62));
        e.transport_jump();
        let _ = e.view();
    }
    // M4 paths: strums (guitar voicings are searched on first use), patterns with the host
    // transport and without, stroke keys, lookahead.
    use wingfret_perform::strum::{StrumMode, VoicingMode};
    for round in 0..12u32 {
        let mut st = EngineSettings::default();
        st.performer.strum.mode =
            if round % 3 == 0 { StrumMode::Strum } else { StrumMode::Pattern };
        st.performer.strum.voicing =
            if round % 2 == 0 { VoicingMode::Guitar } else { VoicingMode::AsPlayed };
        st.performer.strum.pattern = (round % 9) as u8;
        st.lookahead_ms = if round % 4 == 0 { 30.0 } else { 0.0 };
        e.set_settings(&st);
        let root = 48 + (round % 12) as u8;
        for k in [root, root + 4, root + 7] {
            e.queue(0, on(k));
        }
        e.queue(500, on(34 + (round % 4) as u8));
        for b in 0..40 {
            if round % 2 == 0 {
                e.set_transport(Some((b as f64 * 0.02, 24_000.0)));
            } else {
                e.set_transport(None);
            }
            e.render(&mut buf);
        }
        for k in [root, root + 4, root + 7] {
            e.queue(0, off(k));
        }
        e.render(&mut buf);
    }
    // M5 paths: finger plucking, fretless stops and glides, slap and pop with fret collision.
    for round in 0..8u32 {
        let st = EngineSettings {
            plucking: wingfret_perform::Plucking::Fingers,
            fretless: round % 2 == 0,
            ..Default::default()
        };
        e.set_settings(&st);
        e.queue(0, on(32 + (round % 2) as u8));
        e.queue(10, on(40 + round as u8));
        e.queue(4000, on(45 + round as u8));
        for _ in 0..20 {
            e.render(&mut buf);
        }
        e.queue(0, off(40 + round as u8));
        e.queue(0, off(45 + round as u8));
        e.queue(0, on(24));
        e.render(&mut buf);
    }
    e.handle(InputEvent::AllNotesOff);
    e.reset();
    e.render(&mut buf);
    WATCH.with(|w| w.set(false));
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0, "allocations on the audio path");
}
