//! Offline tools: event-script rendering, WAV I/O and analysis (pitch, partials, decay).
//!
//! Everything here runs off the audio thread and may allocate freely.

pub use wingfret_measure as analysis;
pub mod perform_script;
pub mod render;
pub mod script;
pub mod wav;
