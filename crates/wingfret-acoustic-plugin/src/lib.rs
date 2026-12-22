//! Host-facing acoustic routing. No plugin symbols are exported until the playable
//! adapter is ready. Keep the electric plugin out of this dependency graph.
mod host;
pub use host::AUDIO_IO_LAYOUTS;

use wingfret_acoustic_def::{
    AcousticEvent, AcousticVoiceBank, ControlChange, Main, OutputBuses, RenderHarness, Timed,
    Transducers, Transport,
};
use wingfret_acoustic_perform::engine::{Engine, RenderError};
pub use wingfret_registry::ACOUSTIC as IDENTITY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    StereoWithStems,
    Stereo,
    Mono,
}

/// Host enumeration order. The first entry is the default.
pub const LAYOUTS: [Layout; 3] = [Layout::StereoWithStems, Layout::Stereo, Layout::Mono];

impl Layout {
    /// Output bus names and channel counts in host order. There are no audio inputs.
    pub const fn outputs(self) -> &'static [(&'static str, usize)] {
        match self {
            Self::StereoWithStems => &[("Main", 2), ("Mic", 2), ("Piezo", 1)],
            Self::Stereo => &[("Main", 2)],
            Self::Mono => &[("Main", 1)],
        }
    }

    /// Borrow planar host channels for one callback. A disconnected stem is an empty
    /// channel list. Never reinterpret a missing Mic as Piezo or vice versa.
    /// Reject mismatched buffers before the engine advances or writes any samples.
    pub fn bind<'a>(
        self,
        main: &'a mut [&mut [f32]],
        mic: &'a mut [&mut [f32]],
        piezo: &'a mut [&mut [f32]],
    ) -> Option<OutputBuses<'a>> {
        let main = match (self, main) {
            (Self::Mono, [m]) => Main::Mono(m),
            (Self::Stereo | Self::StereoWithStems, [l, r]) => Main::Stereo(l, r),
            _ => return None,
        };
        let mic = match mic {
            [] => None,
            [l, r] if self == Self::StereoWithStems => Some((&mut **l, &mut **r)),
            _ => return None,
        };
        let piezo = match piezo {
            [] => None,
            [p] if self == Self::StereoWithStems => Some(&mut **p),
            _ => return None,
        };
        let buses = OutputBuses { main, mic, piezo };
        buses.checked_len()?;
        Some(buses)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockStatus {
    Rendered,
    Flushed,
    InvalidLayout,
}

impl Layout {
    /// The frame count comes from the host independently of its output buffers.
    /// For an event-only flush, the host may omit every channel.
    pub fn process<B: AcousticVoiceBank, T: Transducers>(
        self,
        engine: &mut Engine<B, T>,
        frames: usize,
        transport: Transport,
        changes: &[Timed<ControlChange>],
        events: &[Timed<AcousticEvent>],
        main: &mut [&mut [f32]],
        mic: &mut [&mut [f32]],
        piezo: &mut [&mut [f32]],
    ) -> Result<BlockStatus, RenderError> {
        if frames == 0 {
            engine.render_discard(transport, changes, events, 0)?;
            return Ok(BlockStatus::Flushed);
        }
        if let Some(out) =
            self.bind(main, mic, piezo).filter(|out| out.checked_len() == Some(frames))
        {
            engine.render(transport, changes, events, out)?;
            return Ok(BlockStatus::Rendered);
        }
        // A zero-frame substitute here would lose every event after offset zero.
        fn silence(bus: &mut [&mut [f32]], frames: usize) {
            for channel in bus {
                let active = frames.min(channel.len());
                channel[..active].fill(0.);
            }
        }
        silence(main, frames);
        silence(mic, frames);
        silence(piezo, frames);
        engine.render_discard(transport, changes, events, frames)?;
        Ok(BlockStatus::InvalidLayout)
    }
}
