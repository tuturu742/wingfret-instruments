//! `wingfret`: offline renderer and analysis tools.

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use wingfret_cli::{analysis, render, script, wav};

#[derive(Parser)]
#[command(name = "wingfret", version, about = "Wingfret offline renderer and analysis tools")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Render an event script (TOML) to a WAV file.
    Render {
        script: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        /// Normalise the peak to -1 dBFS.
        #[arg(long)]
        normalize: bool,
    },
    /// Render every script in a directory into an output directory (normalised).
    RenderAll { dir: PathBuf, out: PathBuf },
    /// Estimate the pitch of a single note in a WAV file.
    Pitch {
        wav: PathBuf,
        /// Expected frequency of partial 1, Hz (used to find partials and report the error).
        #[arg(long)]
        expect: f64,
        /// Inharmonicity guess.
        #[arg(long, default_value_t = 5e-5)]
        b: f64,
        #[arg(long, default_value_t = 0.2)]
        start: f64,
        #[arg(long, default_value_t = 1.0)]
        len: f64,
        /// Print every partial with its deviation from the ideal stiff-string series.
        #[arg(long)]
        verbose: bool,
    },
}

fn render_script(path: &Path, normalize: bool) -> Result<(u32, Vec<f32>), String> {
    let s = script::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
    for w in &s.instrument_warnings {
        eprintln!("warning: {w}");
    }
    let mut x = render::render(&s.instrument, &s.events, &s.spec);
    if normalize {
        wav::normalize(&mut x, 0.891);
    }
    Ok((s.spec.sample_rate as u32, x))
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.cmd {
        Cmd::Render { script, output, normalize } => {
            let (fs, x) = render_script(&script, normalize)?;
            wav::write_mono(&output, fs, &x).map_err(|e| e.to_string())?;
            println!(
                "{} ({:.2} s, peak {:.4})",
                output.display(),
                x.len() as f32 / fs as f32,
                analysis::peak(&x)
            );
        }
        Cmd::RenderAll { dir, out } => {
            let mut entries: Vec<_> = std::fs::read_dir(&dir)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect();
            entries.sort();
            for p in entries {
                let (fs, x) = render_script(&p, true)?;
                let name = p.file_stem().unwrap().to_string_lossy().to_string() + ".wav";
                let o = out.join(name);
                wav::write_mono(&o, fs, &x).map_err(|e| e.to_string())?;
                println!("{}", o.display());
            }
        }
        Cmd::Pitch { wav: path, expect, b, start, len, verbose } => {
            let (fs, x) = wav::read_mono(&path).map_err(|e| e.to_string())?;
            let fs = fs as f64;
            let spec =
                analysis::Spectrum::new(&x, fs, (start * fs) as usize, (len * fs) as usize, 8);
            let fit =
                analysis::fit_pitch(&spec, expect, b, 5000.0, -60.0).ok_or("no partials found")?;
            println!(
                "partial 1 (fit):      {:.4} Hz ({:+.2} cents)",
                fit.f1_fit,
                analysis::cents(fit.f1_fit, expect)
            );
            if let Some(m) = fit.f1_measured {
                println!(
                    "partial 1 (measured): {:.4} Hz ({:+.2} cents)",
                    m,
                    analysis::cents(m, expect)
                );
            }
            println!("inharmonicity B:      {:.3e}", fit.b);
            println!("partials used:        {}", fit.partials.len());
            if verbose {
                let f0 = expect / (1.0 + b).sqrt();
                for p in &fit.partials {
                    let n = p.n as f64;
                    let ideal = n * f0 * (1.0 + b * n * n).sqrt();
                    println!(
                        "  n={:2} {:9.3} Hz  {:+7.2} cents vs B={b:.1e}  amp {:.1} dB",
                        p.n,
                        p.hz,
                        analysis::cents(p.hz, ideal),
                        20.0 * p.amp.log10()
                    );
                }
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
