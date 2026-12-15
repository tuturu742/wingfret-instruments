//! WAV reading and writing (32-bit float, mono).

use std::path::Path;

pub fn write_mono(path: &Path, fs: u32, samples: &[f32]) -> Result<(), hound::Error> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: fs,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for &s in samples {
        w.write_sample(s)?;
    }
    w.finalize()
}

/// Read a WAV file and return (sample rate, first channel as f32).
pub fn read_mono(path: &Path) -> Result<(u32, Vec<f32>), hound::Error> {
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let data: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    Ok((spec.sample_rate, data.into_iter().step_by(ch).collect()))
}

/// Read a WAV file and return (sample rate, every channel as f32).
pub fn read_channels(path: &Path) -> Result<(u32, Vec<Vec<f32>>), hound::Error> {
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let data: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let chans = (0..ch).map(|c| data.iter().skip(c).step_by(ch).copied().collect()).collect();
    Ok((spec.sample_rate, chans))
}

/// Scale so the peak is at `peak` (no-op on silence).
pub fn normalize(samples: &mut [f32], peak: f32) {
    let m = samples.iter().fold(0.0f32, |a, &x| a.max(x.abs()));
    if m > 0.0 {
        let g = peak / m;
        samples.iter_mut().for_each(|x| *x *= g);
    }
}
