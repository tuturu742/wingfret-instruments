use std::f64::consts::TAU;
use wingfret_measure::{Spectrum, Window, cents, peak, rms, t60};

const RATE: f64 = 48_000.0;

#[test]
fn both_windows_recover_off_bin_pitch_and_amplitude() {
    let hz = 196.17;
    let mut x = vec![1.0; 9600];
    x.extend((0..96000).map(|i| (0.25 * (TAU * hz * i as f64 / RATE).sin()) as f32));
    for len in [38400, 96000] {
        let default = Spectrum::new(&x, RATE, 9600, len, 4);
        for window in [Window::BlackmanHarris, Window::Hann] {
            let spectrum = Spectrum::with_window(&x, RATE, 9600, len, 4, window);
            if window == Window::BlackmanHarris {
                assert_eq!(default.mag, spectrum.mag);
            }
            let (pitch, amplitude) = spectrum.peak(190.0, 202.0).unwrap();
            assert!(cents(pitch, hz).abs() < 0.01, "{window:?} {pitch}");
            assert!((amplitude - 0.25).abs() < 0.0001, "{window:?} {amplitude}");
        }
    }
}

#[test]
fn symmetric_hann_has_no_peak_for_short_or_silent_input() {
    for start in [0, 6, 7, 8, 9] {
        let spectrum = Spectrum::with_window(&[0.0; 8], RATE, start, 8, 4, Window::Hann);
        assert!(spectrum.mag.iter().all(|m| m.is_finite()));
        assert!(spectrum.peak(1.0, 20000.0).is_none());
    }
}

#[test]
fn known_level_and_exponential_decay() {
    let tone = |i: usize| 0.5 * (TAU * 1000.0 * i as f64 / RATE).sin();
    let steady: Vec<_> = (0..48000).map(|i| tone(i) as f32).collect();
    assert_eq!(peak(&steady), 0.5);
    assert!((rms(&steady) - 0.5 / 2.0_f64.sqrt()).abs() < 1e-7);
    let decay: Vec<_> = (0..48000)
        .map(|i| (tone(i) * 10.0_f64.powf(-3.0 * i as f64 / RATE / 2.5)) as f32)
        .collect();
    assert!((t60(&decay, RATE, 0.1, 0.9).unwrap() - 2.5).abs() < 1e-5);
}

#[test]
fn one_cent_band_rejects_nearby_tones_even_when_narrower_than_a_bin() {
    let ratio = |offset: f64| 2.0_f64.powf(offset / 1200.0);
    for target in [82.41, 196.0] {
        let lo = target * ratio(-1.0);
        let hi = target * ratio(1.0);
        for offset in [-5.0, -1.5, -0.9, 0.0, 0.9, 1.5, 5.0] {
            let hz = target * ratio(offset);
            let x: Vec<_> = (0..38400).map(|i| (TAU * hz * i as f64 / RATE).sin() as f32).collect();
            for window in [Window::Hann, Window::BlackmanHarris] {
                let s = Spectrum::with_window(&x, RATE, 0, x.len(), 4, window);
                let found = s.peak(lo, hi);
                assert_eq!(
                    found.is_some(),
                    offset.abs() < 1.0,
                    "{window:?} {target} {offset} {found:?}"
                );
                if let Some((pitch, _)) = found {
                    assert!((lo..=hi).contains(&pitch));
                }
            }
        }
    }
}

#[test]
fn peak_selects_the_strongest_in_band_local_maximum_including_endpoints() {
    let s = Spectrum { fs: 20.0, bin_hz: 1.0, mag: vec![1.0, 9.0, 1.0, 2.0, 1.0, 4.0, 1.0, 0.0] };
    assert_eq!(s.peak(1.2, 5.0).unwrap().0, 5.0);
    assert_eq!(s.peak(3.0, 3.0).unwrap().0, 3.0);
    assert!(s.peak(1.01, 2.99).is_none());
    assert!(s.peak(5.01, 5.1).is_none());
}
