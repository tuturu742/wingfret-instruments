//! `wingfret-acoustic --dump-events <performance.jsonl> [--block N] [--only excite]`
//!
//! Prints the bank calls the engine makes for the performance, one JSON object per line, and a
//! summary of the counters on standard error. Fake bank only: no audio.

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut path = None;
    let mut block = None;
    let mut only = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dump-events" => path = args.next(),
            "--block" => match args.next().and_then(|n| n.parse::<usize>().ok()) {
                Some(n) => block = Some(n),
                None => {
                    eprintln!("--block needs a whole number of frames");
                    return ExitCode::from(2);
                }
            },
            "--only" => only = args.next(),
            _ => {
                eprintln!(
                    "usage: wingfret-acoustic --dump-events <file.jsonl> [--block N] [--only <call>]"
                );
                return ExitCode::from(2);
            }
        }
    }
    let Some(path) = path else {
        eprintln!(
            "usage: wingfret-acoustic --dump-events <file.jsonl> [--block N] [--only <call>]"
        );
        return ExitCode::from(2);
    };
    let result = std::fs::read_to_string(&path)
        .map_err(|e| format!("{path}: {e}"))
        .and_then(|text| wingfret_acoustic_cli::read_fixture(&text))
        .and_then(|fixture| wingfret_acoustic_cli::run(&fixture, block));
    match result {
        Ok(run) => {
            let wanted = only.map(|call| format!("\"call\":\"{call}\""));
            for line in run.lines.iter().filter(|l| wanted.as_ref().is_none_or(|w| l.contains(w))) {
                println!("{line}");
            }
            eprintln!(
                "{:?} {:?} {:?} held_at_end={}",
                run.counters, run.diagnostics, run.pairs, run.held_at_end
            );
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
