//! `--body`: a render on a launch model with its body replaced by the modes of a local file.
//! The body here is the six-mode test body of the bank's and the engine's own tests.

use wingfret_acoustic_cli::{read_body, read_fixture, render, render_with_body};
use wingfret_measure::{Spectrum, cents, peak};

/// Mic only: the default mix, where a launch model without a body is silent.
const STEEL6: &str = r#"{"model": "steel6", "courses_open_midi": [[40], [45], [50], [55], [59], [64]], "primary_member": [0, 0, 0, 0, 0, 0], "duration_samples": 48000}"#;

fn note_on(t: u64, key: u8) -> String {
    format!(
        "\n{{\"t\": {t}, \"event\": \"note_on\", \"channel\": 0, \"key\": {key}, \"velocity\": 0.8}}"
    )
}

fn mode(frequency_hz: f64, mobility: f64, q: f64) -> String {
    let mass = q / (2.0 * std::f64::consts::PI * frequency_hz * mobility);
    format!(
        "{{\"frequency_hz\": {frequency_hz}, \"q\": {q}, \"effective_mass_kg\": {mass}, \
         \"radiation_monopole\": 0.7, \"radiation_dipole\": 0.3, \"radiation_axis_deg\": 90.0}}"
    )
}

fn test_body() -> String {
    let modes: Vec<String> = [
        (100.0, 0.045, 30.0),
        (195.0, 0.080, 24.0),
        (380.0, 0.022, 35.0),
        (520.0, 0.009, 36.0),
        (600.0, 0.010, 40.0),
        (750.0, 0.007, 38.0),
    ]
    .into_iter()
    .map(|(f, y, q)| mode(f, y, q))
    .collect();
    format!("{{\"modes\": [{}]}}", modes.join(", "))
}

#[test]
fn a_body_file_makes_the_mic_path_sound() {
    // A4 on the open-string model: far from every mode of the test body.
    let fixture = read_fixture(&format!("{STEEL6}{}", note_on(0, 69))).unwrap();
    let rigid = render(&fixture, None, None).unwrap();
    assert_eq!(peak(&rigid.left), 0.0, "no body, mic only: silent");
    let body = read_body(&test_body()).unwrap();
    assert_eq!(body.modes.len(), 6);
    assert!(body.hf_radiation_gain.is_none() && body.piezo_trim_db.is_none());
    let r = render_with_body(&fixture, None, None, Some(&body)).unwrap();
    let level = peak(&r.left).max(peak(&r.right));
    println!("steel6 A4 through the test body, mic only: peak {level:.4}");
    assert!(level > 0.001 && level < 1.0, "peak {level}");
    let s = Spectrum::new(&r.left, 48_000.0, 4800, 36_000, 4);
    let got = s.peak(428.0, 452.0).unwrap().0;
    println!("pitch {:+.2} cents", cents(got, 440.0));
    assert!(cents(got, 440.0).abs() <= 3.0, "{:+.2} cents", cents(got, 440.0));
}

#[test]
fn the_same_file_gives_the_same_render_at_every_block_size() {
    let text = format!("{STEEL6}{}{}{}", note_on(0, 40), note_on(700, 55), note_on(9000, 64));
    let fixture = read_fixture(&text).unwrap();
    let body = read_body(&test_body()).unwrap();
    let first = render_with_body(&fixture, None, Some(128), Some(&body)).unwrap();
    assert!(peak(&first.left) > 0.001);
    for block in [1, 31, 512, 8192] {
        let again = render_with_body(&fixture, None, Some(block), Some(&body)).unwrap();
        assert_eq!(again, first, "block {block}");
    }
    // Reading the file again gives the same body, to the bit.
    let reread = read_body(&test_body()).unwrap();
    assert_eq!(render_with_body(&fixture, None, Some(128), Some(&reread)).unwrap(), first);
}

#[test]
fn a_malformed_body_file_is_refused() {
    let good = mode(100.0, 0.045, 30.0);
    let with = |from: &str, to: &str| {
        assert!(good.contains(from), "{from}");
        format!("{{\"modes\": [{}]}}", good.replacen(from, to, 1))
    };
    let seven = format!("{{\"modes\": [{}]}}", vec![good.clone(); 7].join(", "));
    let cases: Vec<(&str, String, &str)> = vec![
        ("not JSON", "modes: 100".into(), "body file:"),
        ("a list", format!("[{good}]"), "not an object"),
        ("no modes", "{}".into(), "no `modes` list"),
        ("modes not a list", "{\"modes\": 3}".into(), "no `modes` list"),
        ("empty", "{\"modes\": []}".into(), "0 modes"),
        ("seven modes", seven, "7 modes"),
        (
            "a stray key beside modes",
            format!("{{\"modes\": [{good}], \"name\": 1}}"),
            "unknown key `name`",
        ),
        ("a mode that is a number", "{\"modes\": [1]}".into(), "not an object"),
        ("a misspelt field", with("\"q\"", "\"Q\""), "unknown key `Q`"),
        ("a missing field", with("\"q\": 30, ", ""), "no `q`"),
        ("a string for a number", with("\"q\": 30", "\"q\": \"30\""), "`q` is not a number"),
        ("null", with("\"q\": 30", "\"q\": null"), "`q` is not a number"),
        ("a number too large to hold", with("\"q\": 30", "\"q\": 1e999"), "body file:"),
        (
            "zero frequency",
            with("\"frequency_hz\": 100", "\"frequency_hz\": 0"),
            "`frequency_hz` is 0",
        ),
        (
            "negative frequency",
            with("\"frequency_hz\": 100", "\"frequency_hz\": -100"),
            "`frequency_hz`",
        ),
        ("negative damping", with("\"q\": 30", "\"q\": -30"), "`q` is -30"),
        ("no damping to speak of", with("\"q\": 30", "\"q\": 100000"), "`q` is 100000"),
        (
            "zero mass",
            with("\"effective_mass_kg\": ", "\"effective_mass_kg\": 0, \"x\": "),
            "unknown key `x`",
        ),
        (
            "a huge radiation weight",
            with("\"radiation_monopole\": 0.7", "\"radiation_monopole\": 1e6"),
            "`radiation_monopole`",
        ),
        (
            "an axis of many turns",
            with("\"radiation_axis_deg\": 90", "\"radiation_axis_deg\": 9000"),
            "`radiation_axis_deg`",
        ),
    ];
    for (what, text, why) in &cases {
        let refused = read_body(text).expect_err(what);
        assert!(refused.contains(why), "{what}: {refused}");
    }
    // Mass: zero and negative, written out since the helper computes it.
    for mass in ["0", "-0.5", "0.0000001", "1000"] {
        let text = format!(
            "{{\"modes\": [{{\"frequency_hz\": 100, \"q\": 30, \"effective_mass_kg\": {mass}, \
             \"radiation_monopole\": 0.7, \"radiation_dipole\": 0.3, \"radiation_axis_deg\": 90}}]}}"
        );
        let refused = read_body(&text).expect_err(mass);
        assert!(refused.contains("`effective_mass_kg`"), "{mass}: {refused}");
    }
    // The file as it stands is taken.
    assert_eq!(read_body(&format!("{{\"modes\": [{good}]}}")).unwrap().modes.len(), 1);
}

#[test]
fn a_mode_too_near_half_the_sample_rate_is_refused_at_the_render() {
    // At 44.1 kHz the limit is 19 845 Hz, under the file's own limit of 20 kHz.
    let header = STEEL6.replacen("\"model\"", "\"rate_hz\": 44100, \"model\"", 1);
    let fixture = read_fixture(&format!("{header}{}", note_on(0, 69))).unwrap();
    assert_eq!(fixture.rate_hz, 44_100.0);
    let body = read_body(&format!("{{\"modes\": [{}]}}", mode(19_900.0, 0.001, 30.0))).unwrap();
    let refused = render_with_body(&fixture, None, None, Some(&body)).unwrap_err();
    assert!(refused.contains("0.45 of the sample rate"), "{refused}");
    let body = read_body(&format!("{{\"modes\": [{}]}}", mode(19_000.0, 0.001, 30.0))).unwrap();
    let r = render_with_body(&fixture, None, None, Some(&body)).unwrap();
    assert!(peak(&r.left) < 1.0);
}

/// The three values beside the modes: taken when given, the model's when not, and held to
/// the same limits as the definition's own validation.
#[test]
fn the_values_beside_the_modes_replace_the_models_only_when_given() {
    let fixture = read_fixture(&format!("{STEEL6}{}", note_on(0, 69))).unwrap();
    let plain = test_body();
    let with = |extra: &str| plain.replacen("{\"modes\"", &format!("{{{extra}, \"modes\""), 1);
    let base = render_with_body(&fixture, None, None, Some(&read_body(&plain).unwrap())).unwrap();
    // The model's own values written out give the same render to the bit.
    let def = wingfret_acoustic_cli::model("steel6").unwrap();
    let same = with(&format!(
        "\"hf_radiation_gain\": {}, \"hf_radiation_corner_hz\": {}, \"piezo_trim_db\": {}",
        def.hf_radiation_gain, def.hf_radiation_corner_hz, def.piezo_trim_db
    ));
    let body = read_body(&same).unwrap();
    assert_eq!(body.hf_radiation_gain, Some(def.hf_radiation_gain));
    assert_eq!(render_with_body(&fixture, None, None, Some(&body)).unwrap(), base);
    // Another radiation gain changes the mic path.
    let other =
        read_body(&with(&format!("\"hf_radiation_gain\": {}", def.hf_radiation_gain + 0.5)))
            .unwrap();
    assert_ne!(render_with_body(&fixture, None, None, Some(&other)).unwrap(), base);
    // The piezo trim is heard on the piezo.
    let piezo =
        STEEL6.replacen("\"model\"", "\"controls_initial\": {\"piezo_mix\": 1.0}, \"model\"", 1);
    let fixture = read_fixture(&format!("{piezo}{}", note_on(0, 69))).unwrap();
    let level = |text: &str| {
        let r = render_with_body(&fixture, None, None, Some(&read_body(text).unwrap())).unwrap();
        20.0 * f64::from(peak(&r.left)).log10()
    };
    let (flat, down) =
        (level(&with("\"piezo_trim_db\": 0")), level(&with("\"piezo_trim_db\": -6")));
    println!("piezo peak at 0 dB trim {flat:.2} dBFS, at -6 dB {down:.2} dBFS");
    assert!((flat - down - 6.0).abs() < 0.01, "{:.3} dB", flat - down);
    for (extra, why) in [
        ("\"hf_radiation_gain\": 100", "`hf_radiation_gain` is 100"),
        ("\"hf_radiation_corner_hz\": 500", "`hf_radiation_corner_hz` is 500"),
        ("\"hf_radiation_corner_hz\": 5000", "`hf_radiation_corner_hz` is 5000"),
        ("\"piezo_trim_db\": 60", "`piezo_trim_db` is 60"),
        ("\"piezo_trim_db\": \"loud\"", "`piezo_trim_db` is not a number"),
        ("\"piezo_trim\": 0", "unknown key `piezo_trim`"),
    ] {
        let refused = read_body(&with(extra)).unwrap_err();
        assert!(refused.contains(why), "{extra}: {refused}");
    }
}

/// Through the tool itself: a bad body stops the run before the output exists, the body file
/// is never the output, and `--body` belongs to `--render` only.
#[test]
fn the_tool_checks_the_body_before_it_writes_anything() {
    let dir =
        std::env::temp_dir().join(format!("wingfret-acoustic-cli-body-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("performance.jsonl");
    std::fs::write(&input, format!("{STEEL6}{}", note_on(0, 69))).unwrap();
    let good = dir.join("body.json");
    std::fs::write(&good, test_body()).unwrap();
    let bad = dir.join("bad.json");
    std::fs::write(&bad, test_body().replacen("\"q\": 30", "\"q\": -30", 1)).unwrap();
    let tool = |args: &[&std::path::Path]| {
        let mut run = std::process::Command::new(env!("CARGO_BIN_EXE_wingfret-acoustic"));
        let flags = ["--render", "--out", "--body"];
        for (flag, arg) in flags.iter().zip(args) {
            run.arg(flag).arg(arg);
        }
        run.output().unwrap()
    };
    let wav = dir.join("out.wav");

    let run = tool(&[&input, &wav, &bad]);
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("`q` is -30"));
    assert!(!wav.exists(), "nothing is written for a bad body");

    let run = tool(&[&input, &wav, &dir.join("absent.json")]);
    assert!(!run.status.success());
    assert!(!wav.exists(), "nothing is written for a missing body");

    let run = tool(&[&input, &good, &good]);
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("is the body file itself"));
    assert_eq!(std::fs::read_to_string(&good).unwrap(), test_body());

    let run = tool(&[&input, &wav, &good]);
    let said = String::from_utf8_lossy(&run.stderr).to_string();
    assert!(run.status.success(), "{said}");
    assert!(said.contains("modes at 100, 195, 380, 520, 600, 750 Hz"), "{said}");
    assert!(said.contains("piezo_trim_db the model's"), "{said}");
    assert!(!said.contains("the render is silent"), "{said}");
    assert_eq!(hound::WavReader::open(&wav).unwrap().duration(), 48_001);

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_wingfret-acoustic"))
        .arg("--dump-events")
        .arg(&input)
        .arg("--body")
        .arg(&good)
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(2), "--body is for --render");
    std::fs::remove_dir_all(&dir).unwrap();
}
