//! Performance layer: input handling, string choice, articulations, producing
//! [`PerformanceEvent`]s; plus [`Engine`], which wires it to the sound layer (string bank,
//! pickups, output) without any plugin framework.
//!
//! Real-time safe: no allocation after construction.

pub mod chords;
pub mod engine;
pub mod event;
pub mod fingering;
pub mod performer;
pub mod scheduler;
pub mod strum;

pub use engine::{Engine, EngineSettings, PickupRoles, Plucking};
pub use event::{
    Articulation, EventBuf, InputEvent, InputMode, LegatoKind, NotePriority, OutOfRange,
    PerformanceEvent, PluckKind, ReleaseMode, WheelMode,
};
pub use performer::{FingeringView, LegatoMode, Performer, PerformerSettings};
pub use wingfret_core::BankKind;
