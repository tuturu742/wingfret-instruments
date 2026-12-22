use wingfret_acoustic_def::{
    AcousticEvent, Control, Controls, CourseIndex, Gesture, Main, Note, OutputBuses, RenderHarness,
    Stroke, Timed, Transport,
};
use wingfret_acoustic_plugin::{IDENTITY, LAYOUTS, Layout};

#[test]
fn host_order_and_names_are_stable() {
    assert_eq!(IDENTITY.clap_id, "io.github.wingfret.acoustic");
    assert_eq!(IDENTITY.vst3_id, *b"WingfretAcoust01");
    assert_eq!(LAYOUTS, [Layout::StereoWithStems, Layout::Stereo, Layout::Mono]);
    assert_eq!(LAYOUTS[0].outputs(), &[("Main", 2), ("Mic", 2), ("Piezo", 1)]);
    assert_eq!(LAYOUTS[1].outputs(), &[("Main", 2)]);
    assert_eq!(LAYOUTS[2].outputs(), &[("Main", 1)]);
}

#[test]
fn each_stem_is_independent_and_writes_only_its_own_channels() {
    for (has_mic, has_piezo) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut channels = [[0.; 4]; 5];
        let [l, r, ml, mr, p] = &mut channels;
        let mut main = [l.as_mut_slice(), r.as_mut_slice()];
        let mut mic = [ml.as_mut_slice(), mr.as_mut_slice()];
        let mut piezo = [p.as_mut_slice()];
        let out = Layout::StereoWithStems
            .bind(
                &mut main,
                if has_mic { &mut mic } else { &mut [] },
                if has_piezo { &mut piezo } else { &mut [] },
            )
            .unwrap();
        assert_eq!(out.checked_len(), Some(4));
        let Main::Stereo(a, b) = out.main else { panic!() };
        a.fill(1.);
        b.fill(2.);
        if let Some((a, b)) = out.mic {
            a.fill(3.);
            b.fill(4.);
        }
        if let Some(a) = out.piezo {
            a.fill(5.);
        }
        assert_eq!(
            channels,
            [
                [1.; 4],
                [2.; 4],
                [if has_mic { 3. } else { 0. }; 4],
                [if has_mic { 4. } else { 0. }; 4],
                [if has_piezo { 5. } else { 0. }; 4]
            ]
        );
    }
}

#[test]
fn invalid_connections_are_rejected_before_writing() {
    let mut l = [1.; 4];
    let mut r = [2.; 4];
    let mut aux = [3.; 4];
    let mut main = [l.as_mut_slice(), r.as_mut_slice()];
    assert!(Layout::Mono.bind(&mut main, &mut [], &mut []).is_none());
    assert!(Layout::Stereo.bind(&mut main[..1], &mut [], &mut []).is_none());
    assert!(Layout::Stereo.bind(&mut main, &mut [], &mut [&mut aux]).is_none());
    assert!(Layout::StereoWithStems.bind(&mut main, &mut [&mut aux], &mut []).is_none());
    assert!(Layout::StereoWithStems.bind(&mut main, &mut [], &mut [&mut aux[..3]]).is_none());
    assert!(Layout::Stereo.bind(&mut [&mut l, &mut r[..3]], &mut [], &mut []).is_none());
    assert_eq!([l, r, aux], [[1.; 4], [2.; 4], [3.; 4]]);
}

fn strike(out: OutputBuses<'_>) {
    use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
    use wingfret_acoustic_perform::engine::Engine;
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.);
    let mut engine = Engine::<AcousticBank, AcousticTransducers>::prepare(
        &wingfret_acoustic_models::steel6(),
        48000.,
        2048,
        controls,
        67,
    )
    .unwrap();
    let note = Timed {
        offset_samples: 0,
        event: AcousticEvent::NoteOn {
            note: Note { channel: 0, key: 40, note_id: None },
            velocity: 0.8,
            course: Some(CourseIndex(0)),
            stroke: Stroke::Down,
            gesture: Gesture::Pick,
        },
    };
    engine.render(Transport::default(), &[], &[note], out).unwrap();
}

#[test]
fn mapped_main_matches_direct_render_and_connecting_stems_preserves_it() {
    let mut mono = [0.; 2048];
    let mut direct = [0.; 2048];
    strike(Layout::Mono.bind(&mut [&mut mono], &mut [], &mut []).unwrap());
    strike(OutputBuses { main: Main::Mono(&mut direct), mic: None, piezo: None });
    assert_eq!(mono, direct);
    assert!(mono.iter().any(|x| x.abs() > 1e-6));
    let mut stereo = [[0.; 2048]; 2];
    let [l, r] = &mut stereo;
    strike(Layout::Stereo.bind(&mut [l, r], &mut [], &mut []).unwrap());
    let mut full = [[0.; 2048]; 2];
    let [l, r] = &mut full;
    let mut mic = [[f32::NAN; 2048]; 2];
    let [ml, mr] = &mut mic;
    let mut p = [f32::NAN; 2048];
    strike(Layout::StereoWithStems.bind(&mut [l, r], &mut [ml, mr], &mut [&mut p]).unwrap());
    assert_eq!(stereo, full);
    assert!(mic.iter().flatten().chain(&p).all(|s| s.is_finite()));
    assert!(p.iter().any(|x| x.abs() > 1e-6));
}
