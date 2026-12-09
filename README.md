# Wingfret Guitars

Physically modelled guitar and bass instrument plugin. No samples: every string is simulated.
Built in Rust, exported as CLAP and VST3, Linux first. Licence: GPL-3.0-or-later.

Instruments: **Wren** (6-string), **Kestrel** (7), **Noctule** (9, multiscale), **Tawny** (4-string bass),
**Vesper** (5-string bass).

Main use: a clean instrument-level DI signal for an amp or capture plugin (Neural Amp Modeler,
TONE3000 captures).

> Status: early development. See [docs/implementation-plan.md](docs/implementation-plan.md).

## Layout

| Path | What |
|---|---|
| `crates/wingfret-core` | DSP: delay lines, waveguide string bank, bridge, pickups, safety |
| `crates/wingfret-instrument` | Instrument definitions (TOML), validation, schema versions |
| `crates/wingfret-perform` | Input handling, fingering, scheduler, articulations |
| `crates/wingfret-plugin` | Plugin shell (nice-plug, CLAP + VST3) and GUI |
| `crates/wingfret-cli` | `wingfret` command: offline renders and analysis |
| `instruments/` | Instrument files |
| `docs/` | Architecture and plan |

## Build

```sh
cargo test --workspace
cargo xtask bundle wingfret-plugin --release   # -> target/bundled/Wingfret Guitars.{clap,vst3}
cargo run --release -p wingfret-cli -- --help  # offline renders, pitch analysis, CPU benchmark
```

Bundles built on this machine need its glibc. For hosts in a Flatpak sandbox or on older systems, use the
bundles from CI (built on Ubuntu 22.04, glibc 2.35; `scripts/check-glibc.sh` checks a bundle).

Install for testing: copy `Wingfret Guitars.clap` to `~/.clap/` and `Wingfret Guitars.vst3` to
`~/.vst3/`, then rescan plugins in your host.

CI builds both bundles and runs [clap-validator](https://github.com/free-audio/clap-validator) and
[pluginval](https://github.com/Tracktion/pluginval) on them; the bundles are attached to each CI run.

## Playing

- **Keyboard mode** (default): play notes; Wingfret picks strings and frets like a guitarist. Notes struck
  together are fingered as a chord. A note played while the previous one is still held becomes a hammer-on
  or pull-off on the same string.
- **Keyswitches** (from MIDI 24 upward, configurable; C1 when C4 = 60, C0 in hosts where C5 = 60):
  normal, palm mute, legato, slide, dead notes, harmonics, pinch harmonics, tapping (24 to 31).
- **Harmonics:** play the pitch you want to hear. Natural harmonics (12th, 7th, 5th fret...) when an open
  string has one, otherwise an artificial harmonic: fretted an octave lower, touched 12 frets higher.
- **Ghost notes:** notes softer than "Ghost Notes Below Velocity" (8 %) are picked and muted at once.
- **Realism:** strings ring in sympathy through the bridge (turn off "Mute Unplayed Strings" to hear it
  fully); "String Noise" sets pick scrape, finger squeak on wound strings and release noise; "Fret Buzz"
  lets hard notes hit the next fret; "Humanize" varies timing (late only), velocity and pick position,
  the same way at the same song position every time.
- **Strummer** ("Strummer" parameter):
  - *Strum Chords*: notes played together are strummed (down, up or alternating), with strum time, curve,
    level falloff and how many strings an up stroke reaches. Late notes of a chord join the stroke.
  - *Pattern*: hold a chord and a pattern strums it in time with the host (nine built-in patterns, swing);
    with the transport stopped it runs at the last tempo.
  - *Strum Voicing*: "Notes as Played", or "Guitar Chord Shapes": hold any chord (three notes are enough)
    and it is played as a guitarist would, with muted strings.
  - Stroke keys right after the articulation keyswitches (32 to 35): down stroke, up stroke, chuck
    (muted strings), mute.
  - "Lookahead (DAW playback)" adds 30 ms latency (reported to the host) so strums are centred on the
    beat, chords played slightly apart are gathered and humanising can move notes earlier.
- **Controllers:** mod wheel (CC 1) = vibrato, CC 4 = palm mute amount, CC 64 = sustain (let notes ring), pitch wheel
  bends the last note (2 semitones by default).
- **MPE** and **MIDI guitar** (one channel per string) modes are under Input Mode.
- **Fretboard window** ([preview](docs/images/fretboard-m2.png)): shows what is played where. Click a fret to keep the hand in that position; click the
  nut or right-click to return to automatic fingering.

Offline: `cargo run --release -p wingfret-cli -- play tests/clips/m2-01-palm-mute-chug.toml -o chug.wav`.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).
