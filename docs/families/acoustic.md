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
| `steel12` | 52/40 57/45 62/50 67/55 59/59 64/64 | 635 mm | Wide downstroke |
| `uke4` | 67 60 64 69 or 55 60 64 69 | 380 or 432 mm | High G and Low G |

### A0b definition contract

`AcousticDef` contains a bounded member bank, course list, fret limits, tuning and body.
`CourseIndex(0)` is the bass-side edge, opposite to electric string index zero.
Convert explicitly at F00 boundaries. A downstroke walks increasing physical indices,
including G4, C4, E4, A4 on high-G uke. Upstrokes reverse courses and members.
Never use the pitch-sorted electric strummer here. Mirror only display coordinates.

`CourseDef` has a bounded list of member indices in downstroke order, a zero-based
`primary_member` for the solver and a `first_fret`. Allow one or two members in F01,
six courses and twelve unique members (matching today's string capacity). For steel12
use primary index 1 on the first four courses and 0 elsewhere. MIDI 40 resolves to
course 0 open. Down strikes 52 then 40 and up strikes 40 then 52.

Each member stores open pitch, scale and gauge in metres, linear density in kg/m,
tension in N, loss, stiffness, pluck offset and detune in cents. Reject duplicate
or missing members, invalid primary, unsupported delays and tension outside a proposed
10–150 N per string. Review the range against actual gauges before freeze. Never
clamp tuning by silently changing tension. Use a single `uke4` storage key with
concert 380 mm and tenor 432 mm definitions, each with high-G and low-G presets.

### A4 performance contract

* Solve the primary pitch on playable frets, minimizing hand shift, interruption
  and stretch with course index as tie-breaker. Reserve the entire course. Support
  explicit selection. Count unplayable notes through a bounded display snapshot.
* `AcousticEvent` carries channel, key, optional host note ID, gesture and optional
  course. Each attack gets a monotonic u64 generation. Schedule at most one pending
  partner per course tagged by generation. Retake invalidates the old generation.
  Reset clears pending attacks. With no host ID consume releases FIFO per channel/key.
  Keep a 64-entry ordered ledger for active and stolen attacks, marking stolen
  entries until release. On saturation reject new attacks, count trailing unmatched
  attacks per key in fixed counters and refuse further attacks on that key until
  drained. Never evict a live entry. Saturated counters quarantine that key until reset.
* With no sustain, NoteOff dampens sounding members and cancels pending attacks.
  Under CC64 let the pair complete until pedal-up. Choke and explicit mute override
  sustain immediately. Process host events before due partners at the same sample.
  Test a 6 ms pair with release at 2 ms, with and without hold and choke. On retake
  at 3 ms only the new partner at 9 ms can fire. Test late release after a same-key
  steal, short notes, ledger saturation and block splits.
* Use a shared stop for slides and hammer-ons. Bend both via tension. Touch harmonics
  at the same vibrating-length fraction. Keep separate losses and attack strengths.

## Signal path

```text
pick / nail / string_tap -> individual waveguides <-> passive bridge and body
body_knock  -------------------------------------> top, back and cavity
body velocities -> directional radiation -> two virtual microphones -> main mix
bridge force -> piezo response --------------------------------------> blend
```

### A1 bridge and R1 decision

Use the electric positive-real junction as a comparison. Its displacement filter
states are unsuitable as physical energy coordinates and its piezo preload modifies
reported force. First sweep relative peak admittance 0.005, 0.02, 0.05, 0.1 and 0.2
(the electric loader limit). Compare pitch pull and T60 near and away from the
strongest mode. Keep the electric loader unchanged.

Build a dedicated passive velocity junction with positive string impedances, summed
force, common bridge velocity and up to six damped top, back and air modes. Solve
the instantaneous feedback consistently, for example by implicit midpoint.
Start with one coupled plane. Include ringing tails in that junction. Compare a
second plane with weaker coupling for two-stage decay before R2. Leave the rigid
modal string solver out of the selector.

`BridgePortOutput` is read-only per sample with raw saddle force in N, active mode
count and six velocities in m/s (zero unused entries). Keep piezo preload and
radiation outside the power port. Check finite nonzero readout and identical
feedback with the reader disconnected. Track equal and opposite force × velocity
work at the junction. For travelling velocity waves integrate impedance times
squared amplitude over stored delay samples (divide the sum by sample rate).
Include filter storage derived for each realization and add Σ(mv² + kx²)/2 for
the modes. Do not equate arbitrary biquad state norms with energy.

At each fixed stop after drive removal require E[n+1] ≤ E[n] + ε and E[n] ≤ E[0] + ε
with initial ε = 1e−5 E[0] + 1e−12 J, checked in double precision. Test one and six
strings including the strongest proposed coupling. Motion can do work. Sweep a
±2 semitone bend at 8 Hz for 60 s without replucking, initially cap energy at twice
the starting energy and require monotone decay within tolerance after motion stops.

Measure compensated fundamentals across 80–250 Hz and all open and octave stops.
Keep ±1 cent as the release target. Flag beating, unresolved split peaks or T60
below half the neighbour median for review. Report near-mode deviations separately
within a quarter tone of each resonance. Try per-note phase correction or reduce
coupling before proposing any exception. No implicit pitch waiver.

R1 also requires [reference data](../platform/validation.md) and an owner listening
checkpoint. Render steel open strings and a chord through one mic in the headless
tool and compare blind against level-matched electric synthesis with body EQ. If
the coupled version brings no audible benefit, revise the body or defer expansion.
A4 fixture work can proceed while listening is pending.

### A2 radiation and timing

Use coincident microphones with angle-dependent mode weights. Width varies side
gain from mono to full spread without inter-channel delay. Main mix aligns piezo
to mic flight time (distance / 343 m/s). Keep the raw piezo stem immediate.
Offer a tight mode removing common flight time. Natural mode adds up to 5.84 ms
of musical delay, zero algorithmic latency. Crossfade two fixed delay taps over
20 ms on movement, coalescing new targets. Keep the delay and pan utility independent
of bridge types.

Freeze layout order as stereo Main with stereo Mic and mono Piezo pre-blend auxes,
stereo alone, then mono alone. Test 0.10–2 m movement over 50 ms for clicks and
finite output, steady arrival within one sample, and mono RMS loss below 3 dB at
width 0, 0.5 and 1 versus width zero. At 0.35 m check polarity and 50% blend against
both endpoints. Flag cancellation deeper than 6 dB below 1 kHz relative to the
mean linear magnitudes in occupied bands.

## Control and state proposal

Provisional CLAP `io.github.wingfret.acoustic` and VST3 `WingfretAcoust01`.
Verify uniqueness before freeze. Use a dedicated Wingfret Acoustic preset directory
under the host's supported roots. Schema 1 embeds courses, physical members, body,
model key, scale variant, tuning key, input mode, gesture mapping, timing mode and seed using the [migration rules](../platform/architecture.md).
These are non-automatable. Display names may change independently. Structural changes prepare a replacement off thread. Start on `steel6`.

| Persistent key | Range | Default |
|---|---|---|
| `pluck_pos_m` | 0.03–0.30 m from bridge | 0.12 m |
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

Keep the pick fixed in metres, capped at 90% of current vibrating length.
Check unchanged position and doubled relative position at the octave when uncapped.
Velocity drives excitation. Pitch wheel defaults to ±2 semitones. Offer CC1 vibrato,
CC74 pluck position, pressure damping and CC64 ringing hold. Explicit mutes override
hold. Default direct play preserves sample offsets. A triggered strum sweeps held
targets without delaying direct play. Provide remappable switches and editor equivalents
for direction, thumb, finger, nail, pick, `string_tap`, harmonic and `body_knock`.
Reserve MIDI 24–35 across all models. String taps excite the fretboard string.
Knocks inject a bounded pulse into the body plus a short filtered noise burst
outside feedback. Test centroid and decay against a pluck with no direct string
drive during a knock. Show paired strings and mic placement on a wing soundboard.

## Acceptance by stage

* **A3 data** — validate playable ranges and check f = √(T/μ)/(2L) in Hz within ±1 cent of
  target MIDI pitch at zero detune on every member. After A1 use `fit_pitch` on
  isolated members, rigid then compensated coupled, under the R1 criteria.
* **A5 and A6** — repeat analytic checks for uke, switch and recall both scales
  and both G tunings. Check physical order in mirrored views. Exercise harmonic
  suppression, alternate strokes, held mutes and panic during a strum.
* **A7** — scan beside both F00 classes. Round-trip every parameter ID, embedded
  model, tuning, keyswitch map and bus configuration in CLAP and VST3.
* **A8 and R2** — fit attack brightness and decay against held-out references.
  Publish `steel12-sustain` with seed 67. Downstroke all six open courses every
  250 ms for 60 s at velocity 1 with pedal held, spread 24 ms, pair 2 ms,
  distance 0.35 m, blend 0.5, width 0.4 and gain −6 dB. Also measure one isolated
  full strum with all twelve ringing. Compare one and two planes for cost and
  double decay. Document which ships and repeat the [common gates](../platform/validation.md).
