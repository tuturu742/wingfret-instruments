# Wingfret Acoustic definitions

This crate defines the boundary between instrument data, performance events,
the string bank and the microphone and piezo outputs. It has no runtime dependencies.
Call `AcousticDef::validate` before preparing a bank. Check delay capacity at
the chosen sample rate during preparation.

## Strike response

Each model specifies a `velocity_exponent` from 0.5 through 3.0. The performance
engine is responsible for converting normalized note velocity to strike strength
once, at excitation, using `velocity.powf(velocity_exponent)`. The neutral value
1.0 preserves linear response. Full velocity always gives full strength.
Course assignment uses the original velocity. The bank receives the mapped
strength, and body knocks supply their own strength directly.

Two independent slopes describe how a plucked strike brightens with velocity.
Both default to zero in the launch models.
Use the normalized velocity before the strength curve, with `d = velocity - 0.60`.

* `velocity_hardness` ranges from 0 to 1. Pick stiffness is
  `(hardness + d * velocity_hardness).clamp(0.0, 1.0)`.
* `velocity_contact_octaves` ranges from 0 to 5.5. Contact time in milliseconds
  is `(-d * velocity_contact_octaves).exp2()`. Each octave halves contact time
  as velocity rises. At the maximum slope the duration falls from 9.85 ms to
  0.218 ms, inside the bank's 0.1 to 10 ms limits.

Picks and picked harmonics use both slopes. Finger, thumb and nail strokes
use the contact slope alone. Neither slope changes taps, hammers or dead notes.

Two optional excitation-level scalings default to zero (disabled) unless set by a model:

* `excitation_impedance_ref_kg_per_s` is either `0.0` (disabled) or in `0.05..=10.0` kg/s.
  When positive, the bank multiplies initial transverse velocity by
  `sqrt(excitation_impedance_ref_kg_per_s / z_open_kg_per_s)`.
* `excitation_length_exponent` ranges from `0.0` to `1.0`. When positive, the bank
  multiplies initial transverse velocity by
  `(vibrating_length_m / scale_length_m).clamp(0.1, 1.0).powf(excitation_length_exponent)`.

When enabled, both scalings apply uniformly across all excitation gestures (plucks,
taps, hammers and dead notes) so relative gesture balance stays consistent across
strings and frets.

## Controls

`Controls` uses physical units. Finite updates clamp to the supported range.
Nonfinite updates leave the previous value in place. The key order below is
checked against `Control::ALL`.

| Persistent key | Range | Default |
|---|---|---|
| `pluck_pos_m` | 0.03–0.30 m from bridge, maximum for harmonics | 0.12 m |
| `hardness` | 0 soft to 1 hard | 0.45 |
| `palm_mute` | 0–1 | 0 |
| `strum_ms` | 0–120 ms across chord | 24 ms in strum mode |
| `pair_ms` | 0–8 ms | 2 ms |
| `mic_distance_m` | 0.10–2 m | 0.35 m |
| `mic_angle_deg` | −90…90° | 20° |
| `width` | 0 mono to 1 full side gain | 0.4 |
| `piezo_mix` | 0–1 | 0 |
| `gain_db` | −60…6 dB | −6 dB |
| `pair_detune_cents` | −8…8 cents | 0 |
| `strum_mode` | direct or triggered | direct |
| `capo` | 0–12 frets | 0 |
| `reference_hz` | 415–466 Hz | 440 Hz |
| `bend_range` | 1–12 semitones | 2 |
| `release_mute` | 0 ringing to 1 damped | 0.5 |
| `variation` | 0 off to 1 full strike variation | 0 |

`variation` scales seeded changes in strength, pluck position and pick stiffness.
Sample timing, pair delay and strum spacing stay fixed. Read the amount once
per course attack so a ramp between paired strikes cannot change the amount
for the second member. Use zero for reference comparisons.

For a natural harmonic, the finger touches the string at `L / n` from the
bridge. The pick strikes at `min(pluck_pos_m, L / (2 * n))` so it stays at
or before the first antinode. Here `L` is each member's vibrating length in
metres after applying the capo, and `n` is the requested partial (2 through 5).
For example, on a 0.64 m string the fourth harmonic limits the default 0.12 m
strike to 0.08 m. The control value stays unchanged for the next ordinary note.

## Performance rules

* In direct mode solve simultaneous attacks together, at their sample. Never
  delay a note to collect a chord or refinger earlier notes when another key
  arrives. A spread chord can therefore use a different fingering. Match the
  primary pitch on a playable fret and reserve the whole course. Honor an explicit
  course or count the request as unplaced. Show counts in the bounded snapshot.
* Prefer placements that preserve held notes. Retake a released pitch on its
  ringing course. For overlapping held repeats, use distinct courses when
  playable. For another pitch prefer silence, then ringing, then held. Minimize
  span, hand shift and total fret distance before breaking ties by cutting the
  quieter then older ringing note, then by physical course order. Families reusing
  this allocator should review the repeated-pitch rule for their playing technique.
* The trial gives open strings no hand cost and allows three frets above the
  remembered position without a shift. Remember the position while a fretted
  note is held or until two seconds after the last fretted attack, whichever
  ends later. Check these provisional values by listening in A8b.
* In triggered mode NoteOn sets a silent target. At each strum solve the oldest
  six held, unstolen targets together and count excess requests. Preserve each
  target's identity, course choice, velocity and gesture across strokes. Start
  on the event sample and spread the courses evenly across the stroke in physical
  order, rounding each onset to the nearest sample. A new stroke replaces the
  remaining sweep. Switching modes alone produces no attack. Count and ignore
  strum events in direct mode.
* `AcousticEvent` carries channel, key, optional host note ID, gesture and optional
  course. Each attack gets a monotonic u64 generation. Schedule at most one pending
  partner per course tagged by generation. Retake invalidates the old generation.
  Reset clears pending attacks. With no host ID consume releases FIFO per channel/key.
  Keep a 64-entry ordered ledger for active and stolen attacks, marking stolen
  entries until release. Free entries on NoteOff even under pedal hold.
  On saturation reject new attacks without disturbing any pending partner.
  Count owed anonymous releases per channel and key. Refuse further attacks on
  that key until drained. Host-ID refusals add no anonymous debt. Never evict
  a live entry. Saturated counters quarantine the key until reset, panic or
  channel CC123. Display affected keys.
* A MIDI choke consumes one FIFO entry, including stolen entries. With no
  entry it can cancel one pending step or silence the oldest matching ringing
  course. Skip previously choked courses and those with zero level on every
  member and no pending partner. Explicit selectors reach all matches. CC64,
  CC123 (release respecting sustain) and CC120 (immediate sound-off) act per
  channel. Panic cancels all courses and pending work.
* In direct mode a damping NoteOff (`release_mute` > 0) without sustain cancels
  the pending partner. At zero release damping complete the pair even on 1 ms notes.
  Triggered strokes complete all courses before normal release, including a 10 ms
  six-course stab. Choke, retake and transport jumps can interrupt the gesture.
  Under CC64 let the pair complete until pedal-up. Choke and explicit mute override
  sustain immediately. Process host events before due partners at the same sample.
  Test default damping on a 6 ms pair with release at 2 ms, with and without hold and choke. On retake
  at 3 ms only the new partner at 9 ms can fire. Test late release after a same-key
  steal, short notes, ledger saturation and block splits.
* Use a shared stop for slides and hammer-ons. Bend both via tension. Touch harmonics
  at the same vibrating-length fraction. Keep separate losses and attack strengths.

## Fixtures

`fixtures/acoustic/a8/` holds the Acoustic event lists for the cost and decay
measurements, each as JSON lines and as constants of `Timed<AcousticEvent>`.
The test `tests/a8_sustain_lists.rs` checks them against this crate.
