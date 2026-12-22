//! Host layouts for the acoustic bundle. The default must keep Mic before Piezo
//! even when the host activates just one of the two stems.

use super::{LAYOUTS, Layout};
use nice_plug::prelude::{AudioIOLayout, PortNames};
use std::num::NonZeroU32;

const STEMS: &[(&str, usize)] = Layout::StereoWithStems.outputs();
const CHANNELS: &[NonZeroU32] =
    &[NonZeroU32::new(STEMS[1].1 as u32).unwrap(), NonZeroU32::new(STEMS[2].1 as u32).unwrap()];
const NAMES: &[&str] = &[STEMS[1].0, STEMS[2].0];

const fn descriptor(layout: Layout) -> AudioIOLayout {
    let (main, channels) = layout.outputs()[0];
    let stems = matches!(layout, Layout::StereoWithStems);
    AudioIOLayout {
        main_input_channels: None,
        main_output_channels: NonZeroU32::new(channels as u32),
        aux_input_ports: &[],
        aux_output_ports: if stems { CHANNELS } else { &[] },
        names: PortNames {
            layout: Some(match layout {
                Layout::StereoWithStems => "Stereo + Mic and Piezo",
                Layout::Stereo => "Stereo",
                Layout::Mono => "Mono",
            }),
            main_input: None,
            main_output: Some(main),
            aux_inputs: &[],
            aux_outputs: if stems { NAMES } else { &[] },
        },
    }
}

pub const AUDIO_IO_LAYOUTS: &[AudioIOLayout; LAYOUTS.len()] =
    &[descriptor(LAYOUTS[0]), descriptor(LAYOUTS[1]), descriptor(LAYOUTS[2])];

impl Layout {
    /// Resolve the selected configuration during initialization. Reject unknown
    /// routing instead of guessing the layout from the main channel count.
    pub fn from_host(selected: &AudioIOLayout) -> Option<Self> {
        AUDIO_IO_LAYOUTS.iter().position(|layout| layout == selected).map(|i| LAYOUTS[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_layouts_round_trip_in_order_without_inputs() {
        for (layout, host) in LAYOUTS.into_iter().zip(AUDIO_IO_LAYOUTS) {
            assert_eq!(Layout::from_host(host), Some(layout));
            assert!(host.main_input_channels.is_none() && host.aux_input_ports.is_empty());
            assert_eq!(host.names.aux_outputs.len(), host.aux_output_ports.len());
            let buses = std::iter::once((
                host.names.main_output.unwrap(),
                host.main_output_channels.unwrap(),
            ))
            .chain(
                host.names.aux_outputs.iter().copied().zip(host.aux_output_ports.iter().copied()),
            )
            .map(|(name, channels)| (name, channels.get() as usize))
            .collect::<Vec<_>>();
            assert_eq!(buses, layout.outputs());
        }
    }

    #[test]
    fn swapped_stems_or_an_unexpected_input_cannot_select_a_layout() {
        let mut host = AUDIO_IO_LAYOUTS[0];
        host.names.aux_outputs = &["Piezo", "Mic"];
        assert_eq!(Layout::from_host(&host), None);
        let mut host = AUDIO_IO_LAYOUTS[1];
        host.main_input_channels = NonZeroU32::new(2);
        assert_eq!(Layout::from_host(&host), None);
    }
}
