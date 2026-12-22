//! Performance layer of the acoustic instruments: where each note goes and when it sounds.
//!
//! * [`solver`] places keys on courses and frets.
//! * [`pairs`] times the two members of a paired course.
//! * [`variation`] gives each strike its small seeded differences.
//! * [`ledger`] remembers which note owns which course until its release.
//! * [`engine`] turns host events into calls on a voice bank and renders through the
//!   transducers, sample-accurately and identically for every host block size.
//! * [`display`] is the picture of the engine an editor draws from.
//! * [`fake`] is a recording voice bank and transducers for tests and the event dump.
//!
//! Nothing here allocates after construction.

pub mod display;
pub mod engine;
pub mod fake;
pub mod ledger;
pub mod pairs;
pub mod solver;
pub mod variation;
