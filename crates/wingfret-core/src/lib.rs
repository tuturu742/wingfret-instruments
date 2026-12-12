//! DSP primitives, string banks, bridge coupling, pickups and safety.
//!
//! Nothing in this crate allocates after `prepare()`. Positions are metres from the bridge.
//! Internally, string displacement is stored in millimetres.

pub mod amp;
pub mod bank;
pub mod banks;
pub mod bridge;
pub mod cab;
pub mod capacity;
pub mod convolver;
pub mod delay;
pub mod fft;
pub mod filters;
pub mod modal;
pub mod noise;
pub mod output;
pub mod pickup;
pub mod piezo;
pub mod pitch;
pub mod rig;
pub mod waveguide;

pub use bank::{
    BankOutput, Damping, Excitation, ExcitationKind, Glide, NoiseBurst, Plane, Stop, StringBank,
    Taps, Termination,
};
pub use banks::{BankKind, Banks};
pub use capacity::Capacity;
pub use modal::ModalBank;
pub use waveguide::WaveguideBank;
pub use wingfret_instrument::{InstrumentDef, MAX_STRINGS};

/// Maximum number of tap positions per string (pickups x coils).
pub const MAX_TAPS: usize = 8;
