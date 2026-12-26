# Electric A0a event lists

Inputs for the cost baseline of the existing electric guitars and bass. Each list is a
performance a harness plays through `wingfret_perform::Engine`: every open string struck in a
downstroke every 250 ms for 60 s, with the sustain pedal held.

| List | Instrument | Strings | Events |
|---|---|---|---|
| `wren-sustain` | `instruments/wren.toml`, six-string guitar | 6 | 1441 |
| `noctule-sustain` | `instruments/noctule.toml`, nine-string guitar | 9 | 2161 |
| `vesper-sustain` | `instruments/vesper.toml`, five-string bass | 5 | 1201 |

The cadence, the gap between strings (4.8 ms) and the velocity (1.0) are those of the acoustic
sustain lists in [`fixtures/acoustic/a8`](../../acoustic/a8/README.md), so the cost of a
twelve-string can be compared with the Wren strum. A stroke on more strings takes longer: the
gap is kept, not the length of the stroke.

## Regenerate

From the repository root, with Python 3.11 or later and no other dependency:

```sh
python3 -I fixtures/electric/a0a/make_fixtures.py           # rewrite the lists
python3 -I fixtures/electric/a0a/make_fixtures.py --check   # compare, change nothing
```

The generator reads the open strings from the instrument files and asserts the stroke
schedule of every list before writing it.

## Header

The first line of a file is one JSON object stating everything a render depends on:

- `instrument`: the instrument file, from the repository root. `tuning` says it is played as
  the file has it, with no retune.
- `rate_hz` 48000, `block_frames` 128 and `duration_samples` 2880000. The measurement window
  is `[0, duration_samples)`. Nothing is released inside or after it: the pedal stays down, so
  build a new engine for each run.
- `strings_open_midi`, lowest first, which is the order of a downstroke, and the schedule:
  `stroke_string_offsets_samples`, `stroke_every_samples`, `first_stroke_samples`, `strokes`
  and `excitations_per_stroke`.
- `velocity` and `velocity_curve`: the electric engine has no velocity curve and takes the
  event's velocity, 0 to 1, as it is. `humanisation` is off and `seed` is the humaniser seed.
- `rig`: off. The lists measure the DI output, with no amp and no cabinet.
- `engine_settings`: the settings of `EngineSettings`, each written out. The names are its
  fields, except `pickup_selector` (`pickups.selector`), `keyswitches`
  (`performer.keyswitches`) and `strum_mode` (`performer.strum.mode`). Anything not named
  stays at `EngineSettings::default()`.

The settings are the engine's defaults with what the plugin plays by default: pitch glide and
string beating at 1, and keyswitches off so that the low strings of Noctule and Vesper are
notes. Vesper also carries the Bass entry's defaults: fingers, 140 mm from the bridge, and the
middle selector position.

## Events

Every later line is one event, sorted by `t`, the time in samples. Events that share a time
apply in file order. There are two kinds:

```json
{"t": 0, "event": "cc", "channel": 0, "cc": 64, "value": 1.0}
{"t": 230, "event": "note_on", "channel": 0, "key": 45, "velocity": 1.0}
```

The pedal goes down once, on sample 0, ahead of the first note. Each stroke is then one
`note_on` per open string with the stagger written into the times, so the lists do not depend
on the strummer. A `note_on` for a key that is ringing on the pedal strikes its string again.
