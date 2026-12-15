//! `wingfret`: offline renderer and analysis tools.

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use wingfret_cli::{analysis, perform_script, render, script, wav};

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
    /// Play a performance script (notes, keyswitches, controllers) through the full engine and
    /// write the DI output (calibrated level, not normalised).
    Play {
        script: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        /// String model, overriding the script: waveguide or modal.
        #[arg(long)]
        model: Option<String>,
    },
    /// Render every script in a directory into an output directory. String scripts are
    /// normalised; performance scripts keep the calibrated DI level.
    RenderAll {
        dir: PathBuf,
        out: PathBuf,
        /// String model for performance scripts, overriding the scripts: waveguide or modal.
        #[arg(long)]
        model: Option<String>,
    },
    /// Measure CPU use: render a strummed chord on every string through the full engine.
    Bench {
        #[arg(long, default_value = "instruments/wren.toml")]
        instrument: PathBuf,
        #[arg(long, default_value_t = 48_000.0)]
        sample_rate: f32,
        #[arg(long, default_value_t = 20.0)]
        seconds: f32,
        /// Also run the built-in amp (high gain) and cabinet; with `--ir-ms`, a stereo user IR
        /// of that length instead of the built-in cabinet.
        #[arg(long)]
        rig: bool,
        #[arg(long)]
        ir_ms: Option<f32>,
        /// String model: waveguide or modal.
        #[arg(long, default_value = "waveguide")]
        model: String,
    },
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

fn play_script(path: &Path, model: Option<&str>) -> Result<(u32, Vec<f32>), String> {
    let mut s = perform_script::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(m) = model {
        s.settings.string_model = perform_script::string_model(m).map_err(|e| e.to_string())?;
    }
    Ok((s.sample_rate as u32, perform_script::render(&s)))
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
        Cmd::Play { script, output, model } => {
            let (fs, x) = play_script(&script, model.as_deref())?;
            wav::write_mono(&output, fs, &x).map_err(|e| e.to_string())?;
            println!(
                "{} ({:.2} s, peak {:.1} dBFS)",
                output.display(),
                x.len() as f32 / fs as f32,
                20.0 * analysis::peak(&x).max(1e-9).log10()
            );
        }
        Cmd::RenderAll { dir, out, model } => {
            let mut entries: Vec<_> = std::fs::read_dir(&dir)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect();
            entries.sort();
            for p in entries {
                let (fs, x) = if perform_script::is_perform_script(&p) {
                    play_script(&p, model.as_deref())?
                } else {
                    render_script(&p, true)?
                };
                let name = p.file_stem().unwrap().to_string_lossy().to_string() + ".wav";
                let o = out.join(name);
                wav::write_mono(&o, fs, &x).map_err(|e| e.to_string())?;
                println!("{}", o.display());
            }
        }
        Cmd::Bench { instrument, sample_rate, seconds, rig, ir_ms, model } => {
            let inst = wingfret_instrument::load(&instrument).map_err(|e| e.to_string())?.def;
            if sample_rate <= 0.0 || seconds <= 0.0 {
                return Err("sample_rate and seconds must be positive".into());
            }
            let n = inst.strings.len();
            let mut e = wingfret_perform::Engine::new(inst.clone(), sample_rate);
            let mut settings = wingfret_perform::EngineSettings {
                // As the plugin plays by default.
                pitch_glide: 1.0,
                string_beating: 1.0,
                string_model: perform_script::string_model(&model).map_err(|e| e.to_string())?,
                ..Default::default()
            };
            // Disable keyswitches so extended-range instruments (Noctule) play all strings.
            settings.performer.keyswitches = false;
            e.set_settings(&settings);
            let block = 256;
            let mut buf = vec![0.0f32; block];
            let mut right = vec![0.0f32; block];
            let mut amp_cab = (rig || ir_ms.is_some()).then(|| {
                use wingfret_core::cab::Cab;
                use wingfret_core::rig::{CabChoice, Rig, RigSettings};
                let mut r = Rig::new(sample_rate);
                let mut set = RigSettings { amp_on: true, cab_on: true, ..Default::default() };
                set.amp.voicing = wingfret_core::amp::Voicing::HighGain;
                if let Some(ms) = ir_ms {
                    let n = (ms * 0.001 * sample_rate).max(1.0) as usize;
                    let ir: Vec<f32> = (0..n)
                        .map(|i| (-(i as f32) / (0.2 * n as f32)).exp() * ((i % 5) as f32 - 2.0))
                        .collect();
                    r.set_user_cab(Some(Box::new(Cab::new(&[ir.clone(), ir], sample_rate))));
                    set.cab = CabChoice::User;
                }
                r.configure(&set);
                r
            });
            let total = (seconds * sample_rate) as usize;
            let strum_every = ((sample_rate * 0.5) as usize).max(1);
            let start = std::time::Instant::now();
            let mut pos = 0;
            let mut prev_step: Option<u8> = None;
            while pos < total {
                if pos % strum_every < block {
                    let step = ((pos / strum_every) % 5) as u8;
                    for d in inst.strings.iter().take(n) {
                        if let Some(prev) = prev_step {
                            e.handle(wingfret_perform::InputEvent::NoteOff {
                                channel: 0,
                                key: (d.note as u8).saturating_add(prev),
                                voice_id: None,
                            });
                        }
                        let key = (d.note as u8).saturating_add(step);
                        e.handle(wingfret_perform::InputEvent::NoteOn {
                            channel: 0,
                            key,
                            velocity: 0.9,
                            voice_id: None,
                        });
                    }
                    prev_step = Some(step);
                }
                e.render(&mut buf);
                if let Some(r) = amp_cab.as_mut() {
                    r.process(&mut buf, &mut right);
                }
                pos += block;
            }
            let secs = start.elapsed().as_secs_f64();
            println!(
                "{n} strings at {sample_rate} Hz: {:.1}x real time ({:.2}% of one core)",
                seconds as f64 / secs,
                100.0 * secs / seconds as f64
            );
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
