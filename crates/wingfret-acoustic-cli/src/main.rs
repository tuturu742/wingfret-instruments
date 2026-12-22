//! `wingfret-acoustic --dump-events <performance.jsonl> [--block N] [--only excite]`
//!
//! Prints the bank calls the engine makes for the performance, one JSON object per line, and a
//! summary of the counters on standard error. Fake bank: no audio.
//!
//! `wingfret-acoustic --render <performance.jsonl> --out <file.wav> [--model NAME] [--block N]`
//!
//! Renders the performance with the real string bank and transducers on a launch model, the
//! header's `model` unless one is named, and writes a stereo 32-bit float WAV file. Refuses a
//! performance whose courses are not the model's, and an `--out` that is the performance
//! itself. The file is one frame longer than the header's `duration_samples`.
//!
//! `--body <file.json>` replaces the model's body by the modes in a local file, for trying a
//! body that is not in the repository. See `read_body` for the format and the limits. A
//! malformed file is refused before anything is rendered or created.

use std::path::Path;
use std::process::ExitCode;

const USAGE: &str =
    "usage: wingfret-acoustic --dump-events <file.jsonl> [--block N] [--only <call>]
       wingfret-acoustic --render <file.jsonl> --out <file.wav> [--model <name>] [--block N]
                         [--body <file.json>]";

fn main() -> ExitCode {
    let (mut dump, mut render, mut out, mut model) = (None, None, None, None);
    let mut block = None;
    let mut only = None;
    let mut body: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dump-events" => dump = args.next(),
            "--render" => render = args.next(),
            "--out" => out = args.next(),
            "--model" => model = args.next(),
            "--block" => match args.next().and_then(|n| n.parse::<usize>().ok()) {
                Some(n) => block = Some(n),
                None => {
                    eprintln!("--block needs a whole number of frames");
                    return ExitCode::from(2);
                }
            },
            "--only" => only = args.next(),
            "--body" => match args.next() {
                Some(path) => body = Some(path),
                None => {
                    eprintln!("--body needs a file");
                    return ExitCode::from(2);
                }
            },
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let read = |path: &str| {
        std::fs::read_to_string(path)
            .map_err(|e| format!("{path}: {e}"))
            .and_then(|text| wingfret_acoustic_cli::read_fixture(&text))
    };
    let result = match (dump, render, out) {
        (Some(path), None, None) if model.is_none() && body.is_none() => {
            read(&path).and_then(|f| wingfret_acoustic_cli::run(&f, block)).map(|run| {
                let wanted = only.map(|call| format!("\"call\":\"{call}\""));
                let lines = run.lines.iter();
                for line in lines.filter(|l| wanted.as_ref().is_none_or(|w| l.contains(w))) {
                    println!("{line}");
                }
                eprintln!(
                    "{:?} {:?} {:?} held_at_end={}",
                    run.counters, run.diagnostics, run.pairs, run.held_at_end
                );
            })
        }
        // Checked before anything is rendered or created.
        (None, Some(path), Some(out)) if only.is_none() => {
            // The body is read and checked before the performance is rendered.
            let modes = match &body {
                None => Ok(None),
                Some(file) => wingfret_acoustic_cli::check_not_input(
                    Path::new(file),
                    Path::new(&out),
                    "body file",
                )
                .and_then(|()| std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}")))
                .and_then(|text| {
                    wingfret_acoustic_cli::read_body(&text).map_err(|e| format!("{file}: {e}"))
                })
                .map(Some),
            };
            wingfret_acoustic_cli::check_output(Path::new(&path), Path::new(&out))
                .and(modes)
                .and_then(|modes| read(&path).map(|f| (f, modes)))
                .and_then(|(f, modes)| {
                    wingfret_acoustic_cli::render_with_body(
                        &f,
                        model.as_deref(),
                        block,
                        modes.as_ref(),
                    )
                    .map(|r| (r, modes))
                })
                .and_then(|(r, modes)| {
                    wingfret_acoustic_cli::write_wav(Path::new(&out), &r).map(|()| (r, modes))
                })
                .map(|(r, modes)| {
                    if let (Some(file), Some(body)) = (&body, &modes) {
                        let hz: Vec<String> =
                            body.modes.iter().map(|m| format!("{}", m.frequency_hz)).collect();
                        let or_model =
                            |x: Option<f32>| x.map_or("the model's".into(), |x| x.to_string());
                        eprintln!(
                            "body from {file}: modes at {} Hz; hf_radiation_gain {}, \
                             hf_radiation_corner_hz {}, piezo_trim_db {}",
                            hz.join(", "),
                            or_model(body.hf_radiation_gain),
                            or_model(body.hf_radiation_corner_hz),
                            or_model(body.piezo_trim_db)
                        );
                    }
                    let peak = r.left.iter().chain(&r.right).fold(0.0f32, |a, x| a.max(x.abs()));
                    eprintln!(
                        "{out}: {} frames at {} Hz, peak {:.1} dBFS; {:?} {:?} {:?} held_at_end={}",
                        r.left.len(),
                        r.rate_hz,
                        20.0 * peak.max(1e-10).log10(),
                        r.counters,
                        r.diagnostics,
                        r.pairs,
                        r.held_at_end
                    );
                    if peak == 0.0 {
                        eprintln!(
                            "warning: the render is silent. A model without body modes sounds on \
                         the piezo only; set `piezo_mix` in the header's `controls_initial`."
                        );
                    }
                })
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
