//! The opt-in render with the real bank: the launch models by name, the refusal of a
//! performance written for other strings, and the audio itself.

use wingfret_acoustic_cli::{MODELS, check_output, model, read_fixture, render, write_wav};
use wingfret_measure::{Spectrum, cents, peak};

const STEEL6: &str = r#"{"model": "steel6", "courses_open_midi": [[40], [45], [50], [55], [59], [64]], "primary_member": [0, 0, 0, 0, 0, 0], "duration_samples": 48000, "controls_initial": {"piezo_mix": 1.0}}"#;
const STEEL12: &str = r#"{"model": "steel12", "courses_open_midi": [[52, 40], [57, 45], [62, 50], [67, 55], [59, 59], [64, 64]], "primary_member": [1, 1, 1, 1, 0, 0], "duration_samples": 24000, "controls_initial": {"piezo_mix": 0.5}}"#;

fn note_on(t: u64, key: u8) -> String {
    format!(
        "\n{{\"t\": {t}, \"event\": \"note_on\", \"channel\": 0, \"key\": {key}, \"velocity\": 0.8}}"
    )
}

/// A header that fits the model exactly, written from the model itself.
fn header_for(name: &str) -> String {
    let def = model(name).unwrap();
    let courses: Vec<String> = def
        .courses
        .iter()
        .map(|c| {
            let pitches: Vec<String> = (0..usize::from(c.count))
                .map(|i| def.members[usize::from(c.members[i])].open_midi.to_string())
                .collect();
            format!("[{}]", pitches.join(", "))
        })
        .collect();
    let primary: Vec<String> = def.courses.iter().map(|c| c.primary_member.to_string()).collect();
    format!(
        "{{\"courses_open_midi\": [{}], \"primary_member\": [{}], \"duration_samples\": 24000, \"controls_initial\": {{\"piezo_mix\": 0.5}}}}",
        courses.join(", "),
        primary.join(", ")
    )
}

#[test]
fn a_note_renders_at_its_pitch_on_the_real_model() {
    // The engine chooses the course; the pitch is the key's either way.
    let fixture = read_fixture(&format!("{STEEL6}{}", note_on(0, 57))).unwrap();
    let r = render(&fixture, None, None).unwrap();
    assert_eq!((r.left.len(), r.right.len()), (48_001, 48_001));
    assert!(peak(&r.left) > 0.001 && peak(&r.left) < 1.0);
    let s = Spectrum::new(&r.left, 48_000.0, 4800, 36_000, 4);
    let got = s.peak(214.0, 226.0).unwrap().0;
    assert!(cents(got, 220.0).abs() <= 1.5, "{:+.2} cents", cents(got, 220.0));
    assert_eq!(r.held_at_end, 1);
}

#[test]
fn every_launch_model_renders_a_strummed_chord_under_full_scale() {
    for name in MODELS {
        let def = model(name).unwrap();
        // The open strings, one key per course.
        let mut text = header_for(name);
        for c in &def.courses {
            let key = def.members[usize::from(c.members[usize::from(c.primary_member)])].open_midi;
            text.push_str(&note_on(0, key));
        }
        let fixture = read_fixture(&text).unwrap();
        let r = render(&fixture, Some(name), None).unwrap();
        let top = peak(&r.left).max(peak(&r.right));
        println!("{name}: peak {:.1} dBFS", 20.0 * top.log10());
        assert!(top > 0.001 && top < 1.0, "{name}: peak {top}");
        assert_eq!(r.diagnostics.refused, 0, "{name}");
    }
}

/// Known and expected until the fit gives the launch models a body: at the default mix the
/// output is the mic path alone, which has nothing to radiate, so the render is silent. The
/// tool warns. The test passes over itself once the model has modes, and can then go.
#[test]
fn at_the_default_mix_a_launch_model_without_a_body_is_silent() {
    let text = STEEL6.replace(", \"controls_initial\": {\"piezo_mix\": 1.0}", "");
    assert!(!text.contains("piezo_mix"));
    if !model("steel6").unwrap().modes.is_empty() {
        return;
    }
    let r =
        render(&read_fixture(&format!("{text}{}", note_on(0, 57))).unwrap(), None, None).unwrap();
    assert_eq!(peak(&r.left).max(peak(&r.right)), 0.0);
}

#[test]
fn the_render_is_the_same_for_every_block_size() {
    let mut text = STEEL12.to_owned();
    for (t, key) in [(0, 40), (37, 47), (1000, 52), (5000, 64)] {
        text.push_str(&note_on(t, key));
    }
    let fixture = read_fixture(&text).unwrap();
    let reference = render(&fixture, None, Some(128)).unwrap();
    // Codex: audible, so that the comparison is of sound and not of silence.
    assert!(peak(&reference.left) > 0.01 && peak(&reference.right) > 0.01);
    for block in [1, 31, 64, 512, 8192] {
        let other = render(&fixture, None, Some(block)).unwrap();
        assert!(other == reference, "block {block}");
    }
}

#[test]
fn a_fixture_written_for_other_strings_is_refused() {
    let six = read_fixture(&format!("{STEEL6}{}", note_on(0, 57))).unwrap();
    let why = render(&six, Some("steel12"), None).unwrap_err();
    assert!(why.contains("does not fit `steel12`") && why.contains("course 0"), "{why}");
    let why = render(&six, Some("uke4-tenor-high-g"), None).unwrap_err();
    assert!(why.contains("6 courses and the model 4"), "{why}");
    // The same pitches with another primary member.
    let swapped = STEEL12.replace("[1, 1, 1, 1, 0, 0]", "[0, 1, 1, 1, 0, 0]");
    let why = render(&read_fixture(&swapped).unwrap(), None, None).unwrap_err();
    assert!(why.contains("primary member 0 in the fixture and 1 in the model"), "{why}");
    // The same pitches in the other order within a course.
    let reordered = STEEL12.replace("[52, 40]", "[40, 52]");
    let why = render(&read_fixture(&reordered).unwrap(), None, None).unwrap_err();
    assert!(why.contains("course 0 is [40, 52]"), "{why}");
}

#[test]
fn a_model_must_be_named_and_known() {
    let unnamed = read_fixture(&header_for("nylon6")).unwrap();
    assert!(render(&unnamed, None, None).unwrap_err().contains("no model named"));
    assert!(render(&unnamed, Some("banjo"), None).unwrap_err().contains("unknown model `banjo`"));
    // `uke4` alone, as older headers have it, does not say which ukulele.
    let uke = header_for("uke4-tenor-low-g").replacen('{', "{\"model\": \"uke4\", ", 1);
    assert!(
        render(&read_fixture(&uke).unwrap(), None, None).unwrap_err().contains("unknown model")
    );
    assert!(render(&read_fixture(&uke).unwrap(), Some("uke4-tenor-low-g"), None).is_ok());
}

#[test]
fn the_shared_a8_lists_render_on_their_models() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/acoustic/a8");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "jsonl") {
            continue;
        }
        let fixture = read_fixture(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let r = render(&fixture, None, None).unwrap();
        let top = peak(&r.left).max(peak(&r.right));
        println!("{}: peak {:.1} dBFS", path.file_name().unwrap().display(), 20.0 * top.log10());
        assert!(top > 0.001 && top < 1.0, "{}", path.display());
        seen += 1;
    }
    assert_eq!(seen, 5);
}

#[test]
fn the_wav_file_holds_the_render() {
    let fixture = read_fixture(&format!("{STEEL6}{}", note_on(0, 57))).unwrap();
    let r = render(&fixture, None, None).unwrap();
    let path =
        std::env::temp_dir().join(format!("wingfret-acoustic-render-{}.wav", std::process::id()));
    write_wav(&path, &r).unwrap();
    let mut reader = hound::WavReader::open(&path).unwrap();
    let spec = reader.spec();
    assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (2, 48_000, 32));
    let samples: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(samples.len(), 2 * r.left.len());
    assert!(
        samples
            .chunks(2)
            .zip(r.left.iter().zip(&r.right))
            .all(|(s, (l, r))| s[0] == *l && s[1] == *r)
    );
}

/// Codex: the output must not be the performance under any name.
#[test]
fn an_output_that_is_the_input_is_refused_under_every_name() {
    let dir = std::env::temp_dir().join(format!("wingfret-acoustic-out-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let input = dir.join("performance.jsonl");
    std::fs::write(&input, STEEL6).unwrap();
    let refused = |out: &std::path::Path| {
        let why = check_output(&input, out).unwrap_err();
        assert!(why.contains("is the performance itself"), "{why}");
    };
    refused(&input);
    refused(&dir.join("sub").join("..").join("performance.jsonl"));
    refused(&dir.join(".").join("performance.jsonl"));
    #[cfg(unix)]
    {
        let link = dir.join("link.wav");
        std::os::unix::fs::symlink(&input, &link).unwrap();
        refused(&link);
        let hard = dir.join("hard.wav");
        std::fs::hard_link(&input, &hard).unwrap();
        refused(&hard);
    }
    // Another file, existing or not, is fine.
    let other = dir.join("other.wav");
    assert!(check_output(&input, &other).is_ok());
    std::fs::write(&other, b"old").unwrap();
    assert!(check_output(&input, &other).is_ok());
    assert_eq!(std::fs::read_to_string(&input).unwrap(), STEEL6, "the input is untouched");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Codex: through the tool itself. The render fails before the output is created, with the
/// performance's bytes unchanged, when `--out` is the performance or a link to it.
#[test]
fn the_tool_leaves_the_performance_alone_when_out_points_at_it() {
    let dir = std::env::temp_dir().join(format!("wingfret-acoustic-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("performance.jsonl");
    let text = format!("{STEEL6}{}", note_on(0, 57));
    std::fs::write(&input, &text).unwrap();
    let tool = |out: &std::path::Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_wingfret-acoustic"))
            .arg("--render")
            .arg(&input)
            .arg("--out")
            .arg(out)
            .output()
            .unwrap()
    };
    let mut outs = vec![input.clone(), dir.join(".").join("performance.jsonl")];
    #[cfg(unix)]
    {
        outs.push(dir.join("link.wav"));
        std::os::unix::fs::symlink(&input, &outs[2]).unwrap();
        outs.push(dir.join("hard.wav"));
        std::fs::hard_link(&input, &outs[3]).unwrap();
    }
    for out in &outs {
        let run = tool(out);
        assert!(!run.status.success(), "{}", out.display());
        assert!(String::from_utf8_lossy(&run.stderr).contains("is the performance itself"));
        assert_eq!(std::fs::read_to_string(&input).unwrap(), text, "{}", out.display());
    }
    // And a proper output is written.
    let wav = dir.join("out.wav");
    let run = tool(&wav);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(hound::WavReader::open(&wav).unwrap().duration(), 48_001);
    assert_eq!(std::fs::read_to_string(&input).unwrap(), text);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_body_knock_at_a_block_boundary_sounds_without_holding_a_string() {
    let text = format!(
        "{}\n{}",
        header_for("steel6"),
        r#"{"t":128,"event":"body_knock","strength":0.75}"#
    );
    let fixture = read_fixture(&text).unwrap();
    let a = render(&fixture, Some("steel6"), Some(128)).unwrap();
    let b = render(&fixture, Some("steel6"), Some(511)).unwrap();
    assert_eq!(a.held_at_end, 0);
    let mut at_zero = fixture.clone();
    at_zero.events[0].0 = 0;
    let original = render(&at_zero, Some("steel6"), Some(128)).unwrap();
    for (delayed, direct) in [(&a.left, &original.left), (&a.right, &original.right)] {
        assert_eq!(peak(&delayed[..128]), 0.);
        assert_eq!(&delayed[128..], &direct[..direct.len() - 128]);
    }
    assert!(peak(&a.left[128..]) > 0.);
    assert_eq!(a.left, b.left);
    assert_eq!(a.right, b.right);
}
