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
    e.handle(InputEvent::AllNotesOff);
    e.reset();
    e.render(&mut buf);
    WATCH.with(|w| w.set(false));
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0, "allocations on the audio path");
}
