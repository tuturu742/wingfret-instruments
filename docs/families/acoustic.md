# F01 · Wingfret Acoustic

Proposed first new Linux CLAP and VST3 bundle. Aim for playable fingerstyle, flatpicked
rhythm, nylon melody, shimmering twelve-string chords and reentrant ukulele accompaniment.
See [task ownership](../platform/review.md), [platform contract](../platform/architecture.md)
and [release gates](../platform/validation.md).

## Model and performance contract

Number courses from bass-side edge to treble-side edge, independent of pitch.
MIDI note 60 means middle C. Each list entry is an open course. A pair shares one stop.

| Model key | MIDI courses | Starting scale | First preset |
|---|---|---|---|
| `steel6` | 40 45 50 55 59 64 | 648 mm | Close flatpick |
| `nylon6` | 40 45 50 55 59 64 | 650 mm | Nail and flesh |
| `steel12` | 40/52 45/57 50/62 55/67 59/59 64/64 | 635 mm | Wide downstroke |
| `uke4` | 67 60 64 69 or 55 60 64 69 | 380 mm | High G and Low G |

* Proposed `CourseDef` stores one or two member indices and open pitches. Each member
  owns gauge, linear density, loss, stiffness, pluck offset and fine detune in cents.
  Use metres internally. Limit the definition to six courses and twelve unique members.
  Reject dangling or duplicate membership, impossible tension and unsupported delay lengths.
* Solve playable targets against the primary pitch and fret range of every course.
  Minimize hand shift, held-note interruption and stretch with course index as a stable
  tie-breaker. Reserve the entire course. Support explicit course selection. Do not
  allocate the octave partner as an independent MIDI note. Document unplayable notes
  and expose a dropped-note count through a bounded display snapshot.
* A note ID owns its course until release or steal. Without IDs, match repeated
  channel/key events oldest first and retain bounded cancellation records for stolen
  notes. A late release must never kill a replacement. Reset clears pending attacks.
  Reverse member order on an upstroke. Default spacing 2 ms within a pair, adjustable
  0–8 ms. Cancel an unplayed partner on early release. Damp both on mute or choke.
* Use a shared fret displacement for slides and hammer-ons. Apply bend in cents to
  both members via tension. Touch harmonics at the same vibrating-length fraction.
  Preserve separate losses and attack strengths. Provide a zero-detune test mode and
  optional ±8 cent partner trim. Distinguish course spread from whole-strum timing.

## Signal path

```text
pick / fingertip / nail -> individual waveguides <-> passive bridge and body
tap / knock -------------------------------------> top, back and cavity
body velocities -> directional radiation -> two virtual microphones -> main mix
bridge force -> piezo response --------------------------------------> blend
```

Start with a single energy-accounted bridge port. Sum incoming forces once per sample
and return a common bridge velocity to the strings. Use a passive junction with positive
impedances and damped modes. Track power as force times velocity with opposite signs at
the port. Validate the discrete update before adding explicit top/back coupling.
Fit low cavity, top and back peaks from permitted tap responses. Separate radiation
weights from feedback so moving a mic cannot change string decay. Start within the
existing six bridge modes and add feed-forward detail only where measurements justify it.
The existing rigid-bridge modal string path cannot demonstrate this coupling. Keep it
out of the initial selector. If R1 fails, compare a simpler single-mode termination.

A2 consumes bridge force and modal velocities as read-only signals. Use bounded
fractional delays for distance, smoothed angle-dependent weights and matched polarity.
Start with a coincident mono pair and widen via geometry. Sum to mono for cancellation
tests. Offer stereo main and fixed optional mic and piezo stems, each pre-blend.
Keep a direct monitor path with zero added block latency. Declare any later processing
delay and compensate stems consistently.

## Control and state proposal

Provisional CLAP `io.github.wingfret.acoustic` and VST3 `WingfretAcoust01`.
Verify uniqueness before freeze. Use a dedicated Wingfret Acoustic preset directory
under the host's supported roots. Schema 1 embeds courses, physical members, body,
model key, gesture mapping and seed using the [migration rules](../platform/architecture.md).
Structural changes prepare a replacement off thread. Start on `steel6`.

| Persistent key | Range | Default |
|---|---|---|
| `pluck_pos` | 0.05–0.45 of vibrating length from bridge | 0.18 |
| `hardness` | 0–1 | 0.45 |
| `palm_mute` | 0–1 | 0 |
| `strum_ms` | 0–120 ms across chord | 24 ms in strum mode |
| `pair_ms` | 0–8 ms | 2 ms |
| `mic_distance_m` | 0.10–2 m | 0.35 m |
| `mic_angle_deg` | −90…90° | 20° |
| `width` | 0–1 | 0.4 |
| `piezo_mix` | 0–1 | 0 |
| `gain_db` | −60…6 dB | −6 dB |

Velocity drives excitation. Pitch wheel defaults to ±2 semitones. Offer CC1 vibrato,
CC74 pluck position, pressure damping and CC64 ringing hold. Explicit mutes override
hold. Default direct play preserves sample offsets. A triggered strum sweeps held
targets without delaying direct play. Provide remappable switches and editor equivalents
for direction, thumb, finger, nail, pick, tap, harmonic and body knock. Keep switches
outside the active playing range or on a separate channel. Show course ownership,
paired strings, bridge and mic placement on an original wing-contoured soundboard.

## Work packages and acceptance

| ID | Deliverable | Review evidence |
|---|---|---|
| A0 | F00 fixtures, headless event harness, CPU baseline and identity registry contract | Reopen both electric classes and compare old automation, preset lists, embedded state, pitch and decay on clean main |
| A1 | One waveguide with a bridge port, then six sharing one body | Impulse and swept stops remain finite. Undriven total energy stays within numerical tolerance of its initial bound. A muted neighbour reduces sympathetic response |
| A2 | Mic radiation and bridge-force transducer | Isolated impulses show expected distance delay within one sample, finite mono sum and unchanged feedback with mic movement |
| A3 | Independent steel and nylon definitions and direct play | All open strings and octave stops within ±1 cent. Compare held-out attack brightness and decay against each construction |
| A4 | Course allocator, paired excitation and release | Verify all six intervals, reversed attacks, same-sample choke, delayed note-off after steal, paired bends, block boundaries and twelve active strings |
| A5 | Two uke tunings with short-scale losses | Verify both G pitches, C as lowest high-G note, chord assignment without sorting and recall after switching |
| A6 | Expressive gesture layer | Compare repeated finger and pick patterns, nail attack and muted taps. Verify harmonic node suppression, release under hold and panic during a strum |
| A7 | Adapter, original editor, factory examples, installer and CI entries | First steel slice scans alongside F00. Final matrix recalls every model, tuning, automation and stem in both formats |
| A8 | Fit, optimize and validate | Run all [common checks](../platform/validation.md) including sustained twelve-string strums, mono playback and blind solo and mix review |

Review steel direct play before broadening the editor. If course cost exceeds budget,
profile the junction and radiation independently. Reduce redundant output work first.
Keep the twelve-string experimental until both pitch relationships and attack separation
survive the full stress fixture.
