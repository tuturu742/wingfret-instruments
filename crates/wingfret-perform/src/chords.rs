//! Chord detection and guitar voicings.
//!
//! Held notes are reduced to pitch classes and matched against chord templates. A voicing is then
//! found on the actual instrument (any tuning and string count): a small search over hand
//! positions picks the shape a guitarist would play, with muted strings (`x`) where a string
//! does not fit. Voicings are computed on first use and cached in a fixed table, so the search
//! runs at most once per chord and position, without allocating.

use wingfret_instrument::MAX_STRINGS;

/// A chord template: name and intervals above the root as a bit mask (bit 0 = root).
#[derive(Debug, Clone, Copy)]
pub struct Quality {
    pub name: &'static str,
    pub mask: u16,
    /// Intervals that must sound (bit mask): root and third (or the suspended note).
    pub essential: u16,
}

const fn bits(iv: &[u8]) -> u16 {
    let mut m = 0u16;
    let mut i = 0;
    while i < iv.len() {
        m |= 1 << iv[i];
        i += 1;
    }
    m
}

/// Chord qualities, most common first (ties in detection go to the earlier one).
pub const QUALITIES: [Quality; 15] = [
    Quality { name: "", mask: bits(&[0, 4, 7]), essential: bits(&[0, 4]) },
    Quality { name: "m", mask: bits(&[0, 3, 7]), essential: bits(&[0, 3]) },
    Quality { name: "7", mask: bits(&[0, 4, 7, 10]), essential: bits(&[0, 4, 10]) },
    Quality { name: "m7", mask: bits(&[0, 3, 7, 10]), essential: bits(&[0, 3, 10]) },
    Quality { name: "maj7", mask: bits(&[0, 4, 7, 11]), essential: bits(&[0, 4, 11]) },
    Quality { name: "5", mask: bits(&[0, 7]), essential: bits(&[0, 7]) },
    Quality { name: "sus4", mask: bits(&[0, 5, 7]), essential: bits(&[0, 5]) },
    Quality { name: "sus2", mask: bits(&[0, 2, 7]), essential: bits(&[0, 2]) },
    Quality { name: "6", mask: bits(&[0, 4, 7, 9]), essential: bits(&[0, 4, 9]) },
    Quality { name: "m6", mask: bits(&[0, 3, 7, 9]), essential: bits(&[0, 3, 9]) },
    Quality { name: "dim", mask: bits(&[0, 3, 6]), essential: bits(&[0, 3, 6]) },
    Quality { name: "aug", mask: bits(&[0, 4, 8]), essential: bits(&[0, 4, 8]) },
    Quality { name: "m7b5", mask: bits(&[0, 3, 6, 10]), essential: bits(&[0, 3, 6, 10]) },
    Quality { name: "add9", mask: bits(&[0, 2, 4, 7]), essential: bits(&[0, 2, 4]) },
    Quality { name: "9", mask: bits(&[0, 2, 4, 7, 10]), essential: bits(&[0, 4, 10, 2]) },
];

/// Hand regions a voicing is chosen for: open position, middle, high.
pub const REGIONS: usize = 3;
const REGION_WINDOWS: [(u8, u8); REGIONS] = [(0, 3), (4, 9), (10, 15)];
/// Frets one hand covers in a voicing.
const HAND_FRETS: u8 = 3;
/// Strings a voicing uses at most (the highest ones; lower strings are muted).
const MAX_VOICED: usize = 6;

/// A detected chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub root: u8,
    pub quality: u8,
}

impl Chord {
    pub fn mask(&self) -> u16 {
        rotate(QUALITIES[self.quality as usize].mask, self.root)
    }
}

fn rotate(mask: u16, by: u8) -> u16 {
    let by = by % 12;
    ((mask << by) | (mask >> (12 - by))) & 0x0fff
}

/// Pitch-class set (bit `pc`) of MIDI pitches.
pub fn pitch_classes(pitches: &[f32]) -> u16 {
    pitches.iter().fold(0u16, |m, &p| m | 1 << ((p.round() as i32).rem_euclid(12)))
}

/// Find the chord whose notes are exactly the held pitch classes, preferring the lowest held
/// note as root; otherwise the chord that contains all of them with the fewest extra notes.
pub fn detect(pcs: u16, bass_pc: u8) -> Option<Chord> {
    if pcs == 0 {
        return None;
    }
    let mut best: Option<(i32, Chord)> = None;
    for root in 0..12u8 {
        if pcs & (1 << root) == 0 {
            continue;
        }
        for (q, t) in QUALITIES.iter().enumerate() {
            let m = rotate(t.mask, root);
            // Every held note must belong to the chord.
            if pcs & !m != 0 {
                continue;
            }
            let missing = (m & !pcs).count_ones() as i32;
            let mut score = -10 * missing - q as i32;
            if root == bass_pc % 12 {
                score += 25;
            }
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, Chord { root, quality: q as u8 }));
            }
        }
    }
    best.map(|(_, c)| c)
}

/// Frets of a voicing per string; `None` = muted, strings past the instrument are `None`.
pub type Shape = [Option<u8>; MAX_STRINGS];

/// Voicings per chord and region, found on first use.
#[derive(Debug, Clone)]
pub struct VoicingLibrary {
    open: [f32; MAX_STRINGS],
    n: usize,
    frets: u8,
    capo: u8,
    cache: Vec<Option<Shape>>,
    done: Vec<bool>,
}

impl VoicingLibrary {
    /// `open` are the open-string pitches (string 0 = highest). Allocates the cache.
    pub fn new(open: &[f32], fret_count: u8) -> Self {
        let n = open.len().min(MAX_STRINGS);
        let mut o = [0.0; MAX_STRINGS];
        o[..n].copy_from_slice(&open[..n]);
        let frets = if fret_count == 0 { 24 } else { fret_count };
        let size = 12 * QUALITIES.len() * REGIONS;
        Self { open: o, n, frets, capo: 0, cache: vec![None; size], done: vec![false; size] }
    }

    /// Set the capo fret (0..=12). Real-time safe (clears cached lookup flags without allocating).
    pub fn set_capo(&mut self, capo: u8) {
        let capo = capo.min(12);
        if capo != self.capo {
            self.capo = capo;
            self.done.fill(false);
        }
    }

    fn effective_frets(&self) -> u8 {
        self.frets.saturating_sub(self.capo)
    }

    /// The voicing of `chord` in `region` (0 = open position). Real-time safe: the first call
    /// for a chord and region runs a bounded search (a few thousand shape evaluations).
    pub fn voicing(&mut self, chord: Chord, region: usize) -> Option<Shape> {
        let region = region.min(REGIONS - 1);
        let i = (chord.root as usize * QUALITIES.len() + chord.quality as usize) * REGIONS + region;
        if !self.done[i] {
            self.cache[i] = self.search(chord, region).or_else(|| {
                // Nothing fits in this region (short neck, odd tuning): try the others.
                (0..REGIONS).filter(|&r| r != region).find_map(|r| self.search(chord, r))
            });
            self.done[i] = true;
        }
        self.cache[i]
    }

    fn search(&self, chord: Chord, region: usize) -> Option<Shape> {
        let (lo, hi) = REGION_WINDOWS[region];
        let mut best: Option<(i32, Shape)> = None;
        for w in lo..=hi.min(self.effective_frets().saturating_sub(HAND_FRETS)) {
            if let Some((score, shape)) = self.best_at(chord, w, region == 0)
                && best.is_none_or(|(b, _)| score > b)
            {
                best = Some((score, shape));
            }
        }
        best.map(|(_, s)| s)
    }

    /// Best shape with the hand covering frets `w..w+HAND_FRETS` (and open strings if allowed).
    fn best_at(&self, chord: Chord, w: u8, open_ok: bool) -> Option<(i32, Shape)> {
        let m = chord.mask();
        let max_fret = self.effective_frets();
        // Per string: candidate frets (muted is always a candidate). Strings are ordered highest
        // pitch first (index 0 = high E), so on >6-string guitars we voice the 6 highest strings.
        let mut cand = [[None::<u8>; 6]; MAX_STRINGS];
        let mut count = [0usize; MAX_STRINGS];
        for s in 0..self.n {
            cand[s][0] = None;
            count[s] = 1;
            if s >= MAX_VOICED {
                continue;
            }
            let open = self.open[s] + self.capo as f32;
            let mut push = |f: u8| {
                let pc = ((open.round() as i32 + f as i32).rem_euclid(12)) as u16;
                if m & (1 << pc) != 0 && count[s] < 6 {
                    cand[s][count[s]] = Some(f);
                    count[s] += 1;
                }
            };
            if open_ok {
                push(0);
            }
            for f in w.max(1)..=(w + HAND_FRETS).min(max_fret) {
                push(f);
            }
        }
        // Exhaustive search over the (small) product of candidates.
        let mut best: Option<(i32, Shape)> = None;
        let mut idx = [0usize; MAX_STRINGS];
        loop {
            let mut shape: Shape = [None; MAX_STRINGS];
            for s in 0..self.n {
                shape[s] = cand[s][idx[s]];
            }
            if let Some(score) = self.score(chord, &shape, w)
                && best.is_none_or(|(b, _)| score > b)
            {
                best = Some((score, shape));
            }
            // Next combination.
            let mut s = 0;
            loop {
                if s == self.n {
                    return best;
                }
                idx[s] += 1;
                if idx[s] < count[s] {
                    break;
                }
                idx[s] = 0;
                s += 1;
            }
        }
    }

    fn score(&self, chord: Chord, shape: &Shape, w: u8) -> Option<i32> {
        let q = &QUALITIES[chord.quality as usize];
        let ess = rotate(q.essential, chord.root);
        let mut covered = 0u16;
        let mut sounding = 0i32;
        let mut bass: Option<(f32, u16)> = None;
        let (mut lo_fret, mut hi_fret) = (u8::MAX, 0u8);
        let (mut first_s, mut last_s) = (usize::MAX, 0usize);
        for s in 0..self.n {
            let Some(f) = shape[s] else { continue };
            let p = self.open[s] + self.capo as f32 + f as f32;
            let pc = 1u16 << ((p.round() as i32).rem_euclid(12));
            covered |= pc;
            sounding += 1;
            first_s = first_s.min(s);
            last_s = last_s.max(s);
            if bass.is_none_or(|(b, _)| p < b) {
                bass = Some((p, pc));
            }
            if f > 0 {
                lo_fret = lo_fret.min(f);
                hi_fret = hi_fret.max(f);
            }
        }
        if sounding < 3.min(self.n as i32) || covered & ess != ess {
            return None;
        }
        if lo_fret != u8::MAX && hi_fret - lo_fret > HAND_FRETS {
            return None;
        }
        // Fingers: one barre at the lowest fret, one finger for every other fretted note.
        let fretted_above = (0..self.n).filter(|&s| shape[s].is_some_and(|f| f > lo_fret)).count();
        let barre = (0..self.n).any(|s| shape[s] == Some(lo_fret)) as usize;
        if fretted_above + barre > 4 {
            return None;
        }
        // Muted strings between sounding ones are hard to play.
        let inner_muted = (first_s..=last_s).filter(|&s| shape[s].is_none()).count() as i32;
        let opens = (0..self.n).filter(|&s| shape[s] == Some(0)).count() as i32;
        // Stretch costs, low positions and open strings are easier.
        let span = if lo_fret == u8::MAX { 0 } else { (hi_fret - lo_fret) as i32 };
        let mut score = 10 * sounding - 15 * inner_muted + 6 * opens - 3 * w as i32 - 4 * span;
        score += 6 * (covered & rotate(q.mask, chord.root)).count_ones() as i32;
        if bass.is_some_and(|(_, pc)| pc == 1 << chord.root) {
            score += 30;
        }
        // Doubling the same pitch class many times is fine, but full chords beat thin ones.
        Some(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STANDARD: [f32; 6] = [64.0, 59.0, 55.0, 50.0, 45.0, 40.0];

    fn shape_str(s: &Shape, n: usize) -> String {
        // Written low string first, as chord charts are.
        (0..n).rev().map(|i| s[i].map_or("x".to_string(), |f| f.to_string())).collect()
    }

    #[test]
    fn detects_common_chords_and_inversions() {
        let c = detect(pitch_classes(&[48.0, 52.0, 55.0]), 0).unwrap();
        assert_eq!((c.root, QUALITIES[c.quality as usize].name), (0, ""));
        let am = detect(pitch_classes(&[57.0, 60.0, 64.0]), 9).unwrap();
        assert_eq!((am.root, QUALITIES[am.quality as usize].name), (9, "m"));
        // C/E: the bass is E, but E G C is still C major.
        let ce = detect(pitch_classes(&[52.0, 55.0, 60.0]), 4).unwrap();
        assert_eq!((ce.root, QUALITIES[ce.quality as usize].name), (0, ""));
        let g7 = detect(pitch_classes(&[55.0, 59.0, 62.0, 65.0]), 7).unwrap();
        assert_eq!((g7.root, QUALITIES[g7.quality as usize].name), (7, "7"));
        // Two notes: a power chord.
        let e5 = detect(pitch_classes(&[40.0, 47.0]), 4).unwrap();
        assert_eq!(QUALITIES[e5.quality as usize].name, "5");
    }

    #[test]
    fn open_position_voicings_look_like_a_guitarist_plays_them() {
        let mut lib = VoicingLibrary::new(&STANDARD, 24);
        let v = |lib: &mut VoicingLibrary, root, q| {
            shape_str(&lib.voicing(Chord { root, quality: q }, 0).unwrap(), 6)
        };
        let c = v(&mut lib, 0, 0);
        let g = v(&mut lib, 7, 0);
        let em = v(&mut lib, 4, 1);
        let d = v(&mut lib, 2, 0);
        let am = v(&mut lib, 9, 1);
        eprintln!("C {c}  G {g}  Em {em}  D {d}  Am {am}");
        assert_eq!(em, "022000");
        assert_eq!(am, "x02210");
        assert!(c.starts_with("x3"), "{c}");
        assert!(d.starts_with("xx0") || d.starts_with("x00"), "{d}");
        assert!(g.starts_with('3'), "{g}");
    }

    #[test]
    fn every_chord_has_a_voicing_everywhere() {
        let mut lib = VoicingLibrary::new(&STANDARD, 24);
        for root in 0..12 {
            for q in 0..QUALITIES.len() as u8 {
                for r in 0..REGIONS {
                    let c = Chord { root, quality: q };
                    let s = lib.voicing(c, r).unwrap_or_else(|| panic!("{root} {q} {r}"));
                    let pcs = pitch_classes(
                        &(0..6)
                            .filter_map(|i| s[i].map(|f| STANDARD[i] + f as f32))
                            .collect::<Vec<_>>(),
                    );
                    assert_eq!(pcs & !c.mask(), 0, "wrong notes in {root} {q}");
                }
            }
        }
    }

    #[test]
    fn works_on_basses_and_seven_strings() {
        let bass = [43.0, 38.0, 33.0, 28.0];
        let mut lib = VoicingLibrary::new(&bass, 24);
        let s = lib.voicing(Chord { root: 4, quality: 5 }, 0).unwrap();
        assert!(s.iter().take(4).filter(|f| f.is_some()).count() >= 2);
        let seven = [64.0, 59.0, 55.0, 50.0, 45.0, 40.0, 35.0];
        let mut lib = VoicingLibrary::new(&seven, 24);
        let s = lib.voicing(Chord { root: 7, quality: 0 }, 0).unwrap();
        // Only the six highest strings (indices 0..6) are voiced; string 6 (low B) is muted,
        // and string 0 (high E) is used.
        assert_eq!(s[6], None);
        assert!(s[0].is_some(), "high E should be voiced: {s:?}");
        let nine = [64.0, 59.0, 55.0, 50.0, 45.0, 40.0, 35.0, 30.0, 25.0];
        let mut lib9 = VoicingLibrary::new(&nine, 24);
        let s9 = lib9.voicing(Chord { root: 4, quality: 0 }, 0).unwrap();
        assert_eq!(&s9[6..9], &[None, None, None]);
        assert!(s9[0].is_some(), "high E should be voiced on 9-string: {s9:?}");
        // Capo shifts open pitches so an A major chord with capo 2 uses the open G shape.
        let mut cap = VoicingLibrary::new(&STANDARD, 24);
        cap.set_capo(2);
        let a_capo2 = cap.voicing(Chord { root: 9, quality: 0 }, 0).unwrap();
        assert_eq!(a_capo2[0], Some(3));
        assert_eq!(a_capo2[5], Some(3));
    }
}
