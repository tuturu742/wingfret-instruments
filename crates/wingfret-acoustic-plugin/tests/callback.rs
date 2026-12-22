use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticEvent, Control, ControlChange, Controls, CourseIndex, Gesture, Note, RenderHarness,
    Stroke, Timed, Transport,
};
use wingfret_acoustic_perform::engine::Engine;
use wingfret_acoustic_plugin::{BlockStatus, Layout};

type Steel = Engine<AcousticBank, AcousticTransducers>;
const NOTE: Note = Note { channel: 0, key: 40, note_id: None };

fn held() -> Steel {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.);
    let mut e =
        Steel::prepare(&wingfret_acoustic_models::steel6(), 48000., 32, controls, 67).unwrap();
    let on = Timed {
        offset_samples: 0,
        event: AcousticEvent::NoteOn {
            note: NOTE,
            velocity: 0.8,
            course: Some(CourseIndex(0)),
            stroke: Stroke::Down,
            gesture: Gesture::Pick,
        },
    };
    let status = Layout::StereoWithStems
        .process(&mut e, 0, Transport::default(), &[], &[on], &mut [], &mut [], &mut [])
        .unwrap();
    assert_eq!(status, BlockStatus::Flushed);
    let mut audio = [f32::NAN; 512];
    assert_eq!(
        Layout::Mono
            .process(
                &mut e,
                512,
                Transport::default(),
                &[],
                &[],
                &mut [&mut audio],
                &mut [],
                &mut []
            )
            .unwrap(),
        BlockStatus::Rendered
    );
    assert!(audio.iter().all(|v| v.is_finite()));
    assert!(audio.iter().any(|v| v.abs() > 1e-6));
    e
}

fn release(offset_samples: u32) -> Timed<AcousticEvent> {
    Timed { offset_samples, event: AcousticEvent::NoteOff { target: NOTE.into(), velocity: 0. } }
}

fn tail(e: &mut Steel) -> Vec<f32> {
    let mut out = vec![f32::NAN; 4096];
    let status = Layout::Mono
        .process(e, out.len(), Transport::default(), &[], &[], &mut [&mut out], &mut [], &mut [])
        .unwrap();
    assert_eq!(status, BlockStatus::Rendered);
    assert_eq!(e.counters().dropped, 0);
    assert!(out.iter().all(|v| v.is_finite()));
    out
}

#[test]
fn bufferless_release_matches_release_at_start_of_audio() {
    let mut e = held();
    let mut direct = held();
    let off = [release(0)];
    assert_eq!(
        Layout::Stereo
            .process(&mut e, 0, Transport::default(), &[], &off, &mut [], &mut [], &mut [])
            .unwrap(),
        BlockStatus::Flushed
    );
    let mut expected = [0.; 4096];
    Layout::Mono
        .process(
            &mut direct,
            4096,
            Transport::default(),
            &[],
            &off,
            &mut [&mut expected],
            &mut [],
            &mut [],
        )
        .unwrap();
    assert!(tail(&mut e) == expected);
    assert!(tail(&mut held()) != expected);
}

#[test]
fn rejected_block_preserves_timed_releases_automation_and_block_boundary() {
    let changes = [Timed {
        offset_samples: 43,
        event: ControlChange { control: Control::GainDb, target: -15., duration_samples: 222 },
    }];
    for offset in [0, 17, 32, 127, 128] {
        let mut bad = held();
        let mut good = held();
        let events = [release(offset)];
        let mut left = [f32::NAN; 128];
        let mut mic = [f32::NAN; 127];
        let mut piezo = [f32::NAN; 128];
        let status = Layout::StereoWithStems
            .process(
                &mut bad,
                128,
                Transport::default(),
                &changes,
                &events,
                &mut [&mut left],
                &mut [&mut mic],
                &mut [&mut piezo],
            )
            .unwrap();
        assert_eq!(status, BlockStatus::InvalidLayout);
        assert!(left.iter().chain(&mic).chain(&piezo).all(|&x| x == 0.));
        assert_eq!(
            Layout::Stereo
                .process(
                    &mut good,
                    128,
                    Transport::default(),
                    &changes,
                    &events,
                    &mut [&mut left, &mut piezo],
                    &mut [],
                    &mut []
                )
                .unwrap(),
            BlockStatus::Rendered
        );
        assert!(tail(&mut bad) == tail(&mut good), "offset {offset}");
        assert_eq!(bad.snapshot(), good.snapshot());
    }
}

#[test]
fn host_frame_count_takes_precedence_over_a_consistently_short_bus() {
    let mut e = held();
    let mut short = [f32::NAN; 8];
    let mut direct = held();
    let off = [release(17)];
    assert_eq!(
        Layout::Mono
            .process(
                &mut e,
                64,
                Transport::default(),
                &[],
                &off,
                &mut [&mut short],
                &mut [],
                &mut []
            )
            .unwrap(),
        BlockStatus::InvalidLayout
    );
    assert_eq!(short, [0.; 8]);
    Layout::Mono
        .process(
            &mut direct,
            64,
            Transport::default(),
            &[],
            &off,
            &mut [&mut [0.; 64]],
            &mut [],
            &mut [],
        )
        .unwrap();
    assert!(tail(&mut e) == tail(&mut direct));
}

#[test]
fn no_writes_outside_the_host_block_even_with_invalid_channels() {
    let mut engine = held();
    for frames in [0, 3] {
        let mut main = [1.; 8];
        let mut mic = [2.; 7];
        let mut piezo = [3.; 6];
        let status = Layout::StereoWithStems
            .process(
                &mut engine,
                frames,
                Transport::default(),
                &[],
                &[],
                &mut [&mut main],
                &mut [&mut mic],
                &mut [&mut piezo],
            )
            .unwrap();
        assert_eq!(
            status,
            if frames == 0 { BlockStatus::Flushed } else { BlockStatus::InvalidLayout }
        );
        for (bus, sentinel) in [(&main[..], 1.), (&mic[..], 2.), (&piezo[..], 3.)] {
            assert!(bus[..frames].iter().all(|&x| x == 0.));
            assert!(bus[frames..].iter().all(|&x| x == sentinel));
        }
    }
}

use nice_plug::prelude::Buffer;

#[allow(unsafe_code)]
fn buffer<const N: usize>(channels: [&mut [f32]; N]) -> Buffer<'_> {
    let mut buffer = Buffer::default();
    let frames = channels.first().map_or(0, |c| c.len());
    assert!(channels.iter().all(|c| c.len() == frames));
    // SAFETY: all channels are distinct live mutable slices of the same length.
    // The returned buffer borrows them for its entire lifetime.
    unsafe { buffer.set_slices(frames, |s| s.extend(channels)) };
    buffer
}

#[test]
fn disconnected_host_mic_keeps_piezo_in_its_slot() {
    for mic in [Buffer::default(), buffer([&mut [], &mut []])] {
        let mut engine = held();
        let mut direct = held();
        let mut l = [f32::NAN; 97];
        let mut r = l;
        let mut p = l;
        let mut expected = [[0.; 97]; 3];
        let [el, er, ep] = &mut expected;
        let layout = Layout::StereoWithStems;
        let events = [release(17)];
        let status = layout
            .process_host(
                &mut engine,
                Transport::default(),
                &[],
                &events,
                &mut buffer([&mut l, &mut r]),
                &mut [mic, buffer([&mut p])],
            )
            .unwrap();
        assert_eq!(status, BlockStatus::Rendered);
        layout
            .process(
                &mut direct,
                97,
                Transport::default(),
                &[],
                &events,
                &mut [el, er],
                &mut [],
                &mut [ep],
            )
            .unwrap();
        assert!(p.iter().any(|v| v.abs() > 1e-6));
        assert_eq!([l, r, p], expected);
        assert!(tail(&mut engine) == tail(&mut direct));
    }
}

#[test]
fn host_does_not_move_a_mono_stem_or_ignore_extra_ports() {
    for count in [1, 3] {
        let mut engine = held();
        let mut direct = held();
        let mut l = [f32::NAN; 97];
        let mut r = l;
        let mut mono = l;
        let mut extra = l;
        let events = [release(17)];
        let status = Layout::StereoWithStems
            .process_host(
                &mut engine,
                Transport::default(),
                &[],
                &events,
                &mut buffer([&mut l, &mut r]),
                &mut [buffer([&mut mono]), Buffer::default(), buffer([&mut extra])][..count],
            )
            .unwrap();
        assert_eq!(status, BlockStatus::InvalidLayout);
        assert_eq!([l, r, mono], [[0.; 97]; 3]);
        if count == 3 {
            assert_eq!(extra, [0.; 97]);
        }
        Layout::Mono
            .process(
                &mut direct,
                97,
                Transport::default(),
                &[],
                &events,
                &mut [&mut l],
                &mut [],
                &mut [],
            )
            .unwrap();
        assert!(tail(&mut engine) == tail(&mut direct));
    }
}
