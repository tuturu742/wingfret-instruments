//! Wingfret Acoustic DSP core: passive velocity bridge junction and coupled acoustic waveguide
//! string bank.
//!
//! Real-time safe after `prepare()`: no heap allocation, deallocation, locking, logging or I/O in
//! `render_port()` or any control setter.

pub mod bank;
pub mod bridge;

pub use bank::{AcousticBank, BankError, EnergySnapshot};
pub use bridge::{MAX_PORT_CHANNELS, PassiveBridge};
