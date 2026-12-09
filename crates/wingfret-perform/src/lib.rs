//! Performance layer: input handling, string choice, articulations, producing
//! [`PerformanceEvent`]s; plus [`Engine`], which wires it to the sound layer (string bank,
//! pickups, output) without any plugin framework.
//!
//! Real-time safe: no allocation after construction.

pub mod engine;
pub mod event;
pub mod performer;

pub use engine::{Engine, EngineSettings, PickupRoles};
pub use event::{EventBuf, InputEvent, InputMode, PerformanceEvent, ReleaseMode};
pub use performer::{Performer, PerformerSettings};
