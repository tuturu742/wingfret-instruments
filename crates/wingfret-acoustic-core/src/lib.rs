//! Wingfret Acoustic DSP core: passive velocity bridge junction, coupled acoustic waveguide
//! string bank, and read-only directional microphone / piezo transducers.
//!
//! Real-time safe after `prepare()`: no heap allocation, deallocation, locking, logging or I/O in
//! `render_port()`, `process()`, or any control setter.

pub mod bank;
pub mod bridge;
pub mod radiation;
pub mod transducers;

pub use bank::{AcousticBank, BankError, EnergySnapshot, LEVEL_ENVELOPE_MS};
pub use bridge::{MAX_PORT_CHANNELS, PassiveBridge};
pub use transducers::{AcousticTransducers, TransducerError};
