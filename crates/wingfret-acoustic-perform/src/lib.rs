//! Performance layer of the acoustic instruments: where each note goes and when it sounds.
//!
//! * [`solver`] places keys on courses and frets.
//! * [`pairs`] times the two members of a paired course.
//! * [`ledger`] remembers which note owns which course until its release.
//!
//! Nothing here allocates after construction, and nothing here makes sound: the engine that
//! drives a voice bank with these parts comes with A4b.

pub mod ledger;
pub mod pairs;
pub mod solver;
