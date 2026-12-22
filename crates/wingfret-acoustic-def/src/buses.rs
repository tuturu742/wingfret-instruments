use super::{Main, OutputBuses};

impl OutputBuses<'_> {
    /// Common frame count, or None for mismatched channel lengths.
    pub fn checked_len(&self) -> Option<usize> {
        let n = match &self.main {
            Main::Mono(m) => m.len(),
            Main::Stereo(l, r) if l.len() == r.len() => l.len(),
            Main::Stereo(..) => return None,
        };
        if self.mic.as_ref().is_some_and(|(l, r)| l.len() != n || r.len() != n)
            || self.piezo.as_ref().is_some_and(|p| p.len() != n)
        {
            return None;
        }
        Some(n)
    }

    /// Reborrow a span of every connected channel, preserving absent buses.
    /// Return None on overflow or if any connected channel is too short.
    pub fn span(&mut self, start: usize, len: usize) -> Option<OutputBuses<'_>> {
        let range = start..start.checked_add(len)?;
        let main = match &mut self.main {
            Main::Mono(m) => Main::Mono(m.get_mut(range.clone())?),
            Main::Stereo(l, r) => {
                Main::Stereo(l.get_mut(range.clone())?, r.get_mut(range.clone())?)
            }
        };
        let mic = match &mut self.mic {
            Some((l, r)) => Some((l.get_mut(range.clone())?, r.get_mut(range.clone())?)),
            None => None,
        };
        let piezo = match &mut self.piezo {
            Some(p) => Some(p.get_mut(range)?),
            None => None,
        };
        Some(OutputBuses { main, mic, piezo })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_keep_stems_separate_and_can_be_reborrowed() {
        let mut channels = [[0.; 4]; 5];
        let [l, r, ml, mr, p] = &mut channels;
        let mut out = OutputBuses { main: Main::Stereo(l, r), mic: Some((ml, mr)), piezo: Some(p) };
        for start in [1, 2] {
            let span = out.span(start, 1).unwrap();
            let Main::Stereo(l, r) = span.main else { panic!() };
            let (ml, mr) = span.mic.unwrap();
            for (i, ch) in [l, r, ml, mr, span.piezo.unwrap()].into_iter().enumerate() {
                ch.fill((i + 1) as f32);
            }
        }
        for (i, ch) in channels.into_iter().enumerate() {
            let v = (i + 1) as f32;
            assert_eq!(ch, [0., v, v, 0.]);
        }
    }

    #[test]
    fn checks_connected_channels_and_offset_arithmetic() {
        let mut out =
            OutputBuses { main: Main::Mono(&mut [0.; 4]), mic: None, piezo: Some(&mut [0.; 2]) };
        assert_eq!(out.checked_len(), None);
        assert!(out.span(usize::MAX, 1).is_none());
        assert!(out.span(1, 2).is_none());
        out.piezo = None;
        assert_eq!(out.checked_len(), Some(4));
        let span = out.span(1, 3).unwrap();
        assert!(span.mic.is_none() && span.piezo.is_none());
        assert!(matches!(span.main, Main::Mono(_)));
        assert!(out.span(4, 0).is_some());
        assert!(out.span(4, 1).is_none());
    }
}
