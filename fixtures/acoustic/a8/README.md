# Acoustic A8 event lists

Inputs for the Acoustic cost and decay measurements. Each list is a performance a renderer
plays through the headless engine: the sustain lists are the CPU and decay workloads, the
single-strum lists are the headroom workloads, and the fretted performance is a second
voicing for the microphone-to-piezo level match.

| List | Performance | Events |
|---|---|---|
| `steel6-sustain` | Six open courses, a downstroke every 250 ms for 60 s, pedal held | 254 |
| `steel12-sustain` | The same cadence and settings on the twelve-string | 254 |
| `steel6-single-strum` | One full-velocity downstroke, then ten seconds of ring | 8 |
| `steel12-single-strum` | The same on the twelve-string | 8 |
| `steel6-emajor-07` | A fretted E major in direct mode at strength 0.7, restrummed at 1.5 s, damped at 3 s | 13 |

## Regenerate

From the repository root, with no dependencies beyond Python 3:

```sh
python3 -I fixtures/acoustic/a8/make_sustain_fixtures.py
```

This rewrites every `*.events.jsonl` and `*.events.rs` file here and asserts that each list
is playable. The two forms of a list are always written together.

## Files

- `<name>.events.jsonl`: a header line, then one JSON object per event with its time in
  samples at 48 kHz. Tools read this.
- `<name>.events.rs`: the same events as a `[Timed<AcousticEvent>; N]` constant. Tests
  include it. An anonymous MIDI release is `NoteTarget::Oldest { channel, key }`.
- `cargo test -p wingfret-acoustic-def` checks every list against the contract: each event
  valid, event classes, stroke spacing, keys and pedal ahead of the first stroke, the sixteen
  control keys in the header, what each header says about the end of the window and the stroke
  cadence, and as many JSON lines as constants.

## Header

The header of each list states everything the render depends on:

- `rate_hz`, `block_frames`, `duration_samples` and `seed`. The measurement window is
  `[0, duration_samples)`. `after_measure` then says what that list does at the end, because
  it differs: the sustain lists release at `duration_samples`, the first sample after the
  window, so render that block unmeasured or reset; the single-strum lists have no releases
  and ring past the window; the fretted performance is damped by CC120 inside it.
- `controls_initial` lists every control by its `Control::spec` key. Each list sets `variation` to zero.
- `timing_mode`: natural or tight, prepared state rather than a control.
- `courses_open_midi`, one list per course in downstroke order, and `primary_member`.
- The stroke schedule, as far as the list has one: the course onsets inside a stroke
  (`stroke_course_offsets_samples`, the even spread rounded to the nearest sample) and
  `pair_samples`; `stroke_every_samples` and the stroke count for the sustain lists only; the
  two stroke starts and the per-string spacing for the fretted performance.
- `retake_fade_ms`, `humanisation` and `velocity_curve`, recorded so that lists stay
  comparable.

## Events

In triggered mode a `note_on` sets a held target and does not sound; a `strum` sweeps the held
targets. So each sustain list puts its keys and CC64 down on sample 0, before the first stroke
on the same sample, and then strokes every 12,000 samples: 240 strokes at 0 to 2,868,000, each
sweeping the six courses over 1152 samples with the partner 96 samples behind its first
member. The two sustain lists differ only in the members per course.

## Mapping to `AcousticEvent`

| JSON | `AcousticEvent` |
|---|---|
| `note_on` with `key`, `velocity`, `stroke`, `gesture` | `NoteOn { note, velocity, course: None, stroke, gesture }` |
| `note_off` | `NoteOff { target: NoteTarget::Oldest { channel, key }, velocity: 0.0 }` |
| `cc` | `Cc { channel, cc, value }` with the raw seven-bit value |
| `strum` | `Strum { stroke }` |

Velocity is already 0 to 1 in these files. An adapter that reads MIDI converts by 127 first.

## Not here

Expected engine logs for these lists are not in the repository yet. They belong with the tool
that produces them.
