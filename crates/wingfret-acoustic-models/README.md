# Wingfret Acoustic models

The launch models of the Acoustic family as data: which strings each model has, how they are
grouped into courses, and where each course stops being playable.

| Function | Model | Courses | Scale |
|---|---|---|---|
| `steel6` | Steel six-string, light gauge | 6 single | 648 mm |
| `steel12` | Steel twelve-string, light gauge | 4 octave, 2 unison | 635 mm |
| `nylon6` | Nylon six-string, normal tension | 6 single | 650 mm |
| `uke4` | Ukulele, concert or tenor, high or low fourth course | 4 single | 380 or 432 mm |

Every model passes `AcousticDef::validate` at every reference pitch. Call it before
preparing a bank, as the contract asks.

## Where the numbers come from

They are not all alike, so each field states its kind.

- **Strings: taken from published tension charts.** Open pitch, scale, linear density,
  diameter and construction of one common set of each kind. A chart rounds its tensions too
  much to serve as the pitch source, so linear density is derived from the chart's tension at
  the chart's scale, and the contract derives tension from the open pitch.
- **Steel loss: fitted starting values.** The six-string's decay holds the result of a fit of
  the rendered bank's band decay to a reference recording. It is the string's own loss: a
  body takes energy on top. The fit was made with a provisional body in the bank, so the
  values are refitted when a body is fitted for the repository. The twelve-string takes them
  by pitch, with its octave strings interpolated between the six-string's.
- **Stiffness: estimated.** Plain steel takes its pinned-end value times 1.25, the ratio
  measured on the two plain strings of the steel reference. Wound steel takes the electric
  family's value by gauge.
- **Piezo trim: a starting value.** Measured per model on a provisional body. It balances the
  microphone and piezo stems only once a body is fitted.
- **Nylon and ukulele loss and stiffness: starting values read from the training renders of
  their references.** For loss, each string is set to the decay of its open fundamental and of
  the band around 2 kHz on that recording, then corrected once through the rigid bank, so that
  on a rigid bridge every open string decays as it does on the reference. That decay includes
  the drain of the reference's own body, so the values are refitted when a body is fitted.
- **The ukulele** was read on a tenor, at full velocity. Its fourth course has its own values
  for each tuning. The other three strings are the same strings in both tunings and take one
  value each, pooled over both renders, so that switching tuning does not change how long they
  ring. The concert takes the tenor's loss. Its stiffness follows from the tenor's by
  `d^4 / (T L^2)` of its own strings: 1.5 to 1.6 times higher on the monofilaments, 1.66 on the
  wound fourth course.
- **Velocity: a starting exponent per guitar.** The bank is linear, and the engine raises
  velocity to this power. Each guitar's exponent is its reference's rise in loudness from pp to
  ff over the linear rise: 1.44, 1.38 and 1.62. A8a fits it again once velocity also drives
  brightness. The ukuleles stay linear until then, because there loudness and brightness rise
  together by too much to tell apart from loudness alone.
- **Not fitted through the bank yet.** A8a fits what the bank renders against the renders of
  the reference.
- **Frets: a playable range, not physics.** 20 for the steel models, 19 for the nylon, 15 for
  the concert ukulele and 18 for the tenor.

The sources are named in a provenance note kept outside the repository.

## What is not here

- **No body.** Every model has a rigid bridge. The strings sound on the piezo bus and nothing
  reaches the microphone bus. They also ring longer than a real instrument, because no body
  drains them: the steel six-string's open strings ring 9 to 19 s in the low band here against
  5 to 14 s on the reference. Say so in the first listening note that uses these models, so
  that a long ring is not reported as a defect. Body modes are a separate fit and are added
  when that fit is cleared for the repository.
- **No intonation and no pluck offset.** Both are zero until measured.
- **No stored tension.** The contract derives tension from the open pitch, so none is kept.

## Tests

- `tests/models.rs`: the brief's first-stage gate on every model. Each member is within one
  cent of its pitch at zero detune, its derived tension reproduces the published chart, and a
  plain string has the density of its material. The courses and scales match the brief's
  model table, including the re-entrant ukulele, which is never sorted by pitch.
- `tests/engine.rs`: every model in the real bank and transducers at 44.1 to 192 kHz. One pick
  stroke on any string sounds on the piezo bus and leaves the microphone bus silent.

The first partial has not been measured through the bank on these definitions. That waits for
the shared estimator, so that A3 and A8 measure pitch the same way.
