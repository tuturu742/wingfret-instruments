//! Loading a user cabinet impulse response (WAV). Runs on the builder thread or at activation,
//! never on the audio thread.

use std::path::Path;
use wingfret_core::cab::{Cab, prepare_ir};

/// A failed load is an explicit switch to bypass. The same box carries the
/// previous cabinet back to the builder so the audio thread never frees it.
pub struct CabUpdate {
    generation: u32,
    rate: f32,
    cab: Option<Box<Cab>>,
}

impl CabUpdate {
    pub fn load(path: &str, rate: f32, generation: u32) -> (Self, String) {
        let (cab, status) = if path.trim().is_empty() {
            (None, String::new())
        } else {
            match load_cab(path, rate) {
                Ok((cab, status)) => (Some(Box::new(cab)), status),
                Err(message) => (None, message),
            }
        };
        (Self { generation, rate, cab }, status)
    }

    pub fn install(
        &mut self,
        rig: &mut wingfret_core::rig::Rig,
        rate: f32,
        generation: u32,
    ) -> bool {
        if self.generation != generation || self.rate != rate {
            return false;
        }
        self.cab = rig.set_user_cab(self.cab.take());
        true
    }
}

/// Reads a WAV file (mono or stereo; integer or float samples) and prepares it for `fs`.
pub fn load_cab(path: &str, fs: f32) -> Result<(Cab, String), String> {
    let path = path.trim();
    let mut r = hound::WavReader::open(Path::new(path)).map_err(|e| format!("cannot read: {e}"))?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let data: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => {
            r.samples::<f32>().collect::<Result<_, _>>().map_err(|e| e.to_string())?
        }
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            r.samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        }
    };
    let chans: Vec<Vec<f32>> =
        (0..ch.min(2)).map(|c| data.iter().skip(c).step_by(ch).copied().collect()).collect();
    let prepared = prepare_ir(&chans, spec.sample_rate as f32, fs)
        .ok_or_else(|| "the file holds no usable impulse response".to_string())?;
    let len_ms = prepared[0].len() as f32 / fs * 1000.0;
    let name =
        Path::new(path).file_name().map_or(path.into(), |n| n.to_string_lossy().into_owned());
    let kind = if prepared.len() > 1 { "stereo" } else { "mono" };
    Ok((Cab::new(&prepared, fs), format!("{name}: {kind}, {len_ms:.0} ms")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_a_stereo_int_wav_and_reports_errors() {
        let dir = std::env::temp_dir().join(format!("wingfret-ir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cab.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..2000 {
            let v = ((-(i as f32) / 200.0).exp() * 4_000_000.0) as i32;
            w.write_sample(v).unwrap();
            w.write_sample(-v / 2).unwrap();
        }
        w.finalize().unwrap();
        let (cab, status) = load_cab(path.to_str().unwrap(), 48_000.0).unwrap();
        assert_eq!(cab.sample_rate(), 48_000.0);
        assert!(status.contains("stereo"), "{status}");
        assert!(load_cab(dir.join("missing.wav").to_str().unwrap(), 48_000.0).is_err());
        let mut rig = wingfret_core::rig::Rig::new(48_000.0);
        rig.configure(&wingfret_core::rig::RigSettings {
            cab_on: true,
            cab: wingfret_core::rig::CabChoice::User,
            ..Default::default()
        });
        let (mut update, _) = CabUpdate::load(path.to_str().unwrap(), 48_000.0, 1);
        assert!(update.install(&mut rig, 48_000.0, 1));
        assert!(rig.has_user_cab());
        let mut input = [0.0; 128];
        input[0] = 0.25;
        let mut left = input;
        let mut right = [0.0; 128];
        rig.process(&mut left, &mut right);
        assert_ne!(left, right, "the stereo cabinet should be active");
        let (mut failed, error) =
            CabUpdate::load(dir.join("missing.wav").to_str().unwrap(), 48_000.0, 2);
        assert!(!error.is_empty());
        assert!(!failed.install(&mut rig, 48_000.0, 3));
        assert!(!failed.install(&mut rig, 96_000.0, 2));
        assert!(rig.has_user_cab());
        assert!(failed.install(&mut rig, 48_000.0, 2));
        assert!(!rig.has_user_cab());
        // Continue processing without resetting the rig. The failed load must
        // remove both the old filter and its remaining tail on the next block.
        left = input;
        rig.process(&mut left, &mut right);
        assert_eq!(left, input);
        assert_eq!(right, input);
        assert!(failed.cab.is_some(), "return the old cabinet to the builder");
        assert!(CabUpdate::load("", 48_000.0, 3).0.cab.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
