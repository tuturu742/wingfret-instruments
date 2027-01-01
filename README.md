<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="design/logo/wingfret-logo.svg">
    <img src="design/logo/wingfret-logo-ink.svg" alt="Wingfret logo: a guitar whose body turns into a wing, with a feather headstock" height="200">
  </picture>
</p>

# Wingfret Guitars

Physically modelled guitar and bass instrument plugin. No samples: every string is simulated.
Built in Rust, exported as CLAP and VST3, Linux first. Licence: GPL-3.0-or-later.

Two plugins from one library, sharing one engine and the same parameters:

| Plugin | Instruments | Defaults |
|---|---|---|
| **Wingfret Guitars** | **Wren** (6-string), **Kestrel** (7), **Noctule** (9, multiscale), **Swift** (three single coils), **Rook** (24.75", two humbuckers), **Linnet** (bridge and neck single coils) | pick, bridge pickup, keyswitches from 0 |
| **Wingfret Bass** | **Tawny** (4-string bass), **Vesper** (5-string, low B), **Serotine** (4-string, split-coil pickup) | fingers, both pickups, keyswitches from 0 |

The "Instrument" parameter switches instrument within a plugin without losing settings.

Use the clean instrument-level DI output to drive an external amp or capture plugin.

> Status: preview, working towards 0.1.0. The milestones of [docs/implementation-plan.md](docs/implementation-plan.md) are built; the sound and playing are being tuned against real instruments. See [CHANGELOG.md](CHANGELOG.md) for what changed and [docs/roadmap.md](docs/roadmap.md) for what is still open.

## Layout

| Path | What |
|---|---|
| `crates/wingfret-core` | DSP: delay lines, waveguide string bank, bridge, pickups, safety |
| `crates/wingfret-instrument` | Instrument definitions (TOML), validation, schema versions |
| `crates/wingfret-perform` | Input handling, fingering, scheduler, articulations |
| `crates/wingfret-plugin` | Plugin shell (nice-plug, CLAP + VST3) and GUI |
| `crates/wingfret-acoustic-plugin` | Acoustic adapter library with Main, Mic and Piezo routing. Host exports are pending. |
| `crates/wingfret-cli` | `wingfret` command: offline renders and analysis |
| `instruments/` | Instrument files |
| `docs/` | Architecture and plan |

## Build

```sh
cargo test --workspace
cargo xtask bundle wingfret-plugin --release   # -> target/bundled/Wingfret Guitars.{clap,vst3}
                                               #    (both plugins are in these two bundles)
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
- **Keyswitches** start at MIDI 0 in both plugins. The first ten keys select normal, palm mute,
  legato, slide, dead notes, harmonics, pinch harmonics, tapping, slap and pop. "Keyswitch Base
  Key" can move the group up to MIDI 114. Older guitar projects with base 24 keep that setting.
  Set it to 0 to free the low notes on Kestrel and Noctule.
- **Tuning:** the Tuning menu in the window header (Standard, Drop D, Double drop D, Drop C, C standard, half
  and whole step down, DADGAD, open D, G, E and A; the seven-string has its own rows, the four-string bass
  has Drop D). "Semitones per string" moves single strings by whole semitones on top of the preset; the menu
  then reads "preset + per string", and "Return to preset" clears them. Fine tuning in cents stays with each
  string's Detune parameter. The fretboard and the fingering follow: in Drop D a low D is the open low string.
  Tunings move the shapes, and a chord that becomes too wide for the hand is not forced: a
  root-fifth-octave from the low B's first fret, in the rows that lower the string above it, comes
  out as the root alone, as it would under a hand. The tuning is saved with the project; no preset
  carries it. Choosing another instrument and coming back gives the built-in one in Standard;
  loading the project again brings its tuning back. A semitone the instrument cannot take, too low or
  beyond its strings' tension, is refused with the reason. With "Keyswitch Base Key" above 0, as older
  projects keep at 24, a tuning that drops a string among the keyswitches is pointed out under the
  tuning controls: set the base to 0 to free those notes.
- **Bass techniques:** "Plucking" chooses pick or fingers. *Slap* plays the lower half of the strings with
  the thumb and pops the upper half; *Pop* pops every note. Both strike the string over the end of the neck
  and let it bounce off the frets. "Fretless" (or an instrument with no frets) stops the string with the
  fingertip: softer highs, and slides glide instead of stepping.
- **Strings:** "Standard" or "Heavy" (Sound tab), in both string models. Heavy is a thicker set tuned
  to the same notes, as on metal instruments: a little stiffer, held a moment longer by the pick, and
  the partials from about 150 Hz to 1.2 kHz die a quarter sooner, a drier, tighter note. The lowest
  partials ring as long as before.
- **Harmonics:** play the pitch you want to hear. Natural harmonics (12th, 7th, 5th fret...) when an open
  string has one, otherwise an artificial harmonic: fretted an octave lower, touched 12 frets higher.
- **Ghost notes:** notes softer than "Ghost Notes Below Velocity" (8 %) are picked and muted at once.
- **Realism:** strings ring in sympathy through the bridge (turn off "Mute Unplayed Strings" to hear it
  fully); "String Noise" sets pick scrape, finger squeak on wound strings and release noise; "Fret Buzz"
  lets hard notes hit the next fret; "Humanize" varies timing (late only), velocity and pick position,
  the same way at the same song position every time.
- **Pitch glide:** a plucked string is stretched by its own swing, so each note starts a few cents sharp
  and settles in about a second: most on wound strings and hard notes (Wren 22 cents at full velocity,
  Rook 6, the basses 4 to 9; `pluck_glide_cents` in the instrument file). "Pitch Glide" (Feel tab)
  scales it; 0 % plays every note dead in tune from its first moment.
- **Sustain:** every guitar has its own sustain per string, and on the Wren and the Swift notes high
  up the neck fade sooner (`t60_low_s` per string and `fretted_decay_per_khz` in the instrument file).
- **Pick snap:** a picked note's first tenth of a second is brighter than what rings on, more so the
  harder the note and the pick ("Pick Hardness"). Fingered notes have none.
- **String beating:** a real string swings in two planes, a little apart in pitch and decay, so its
  partials beat slowly and a note fades fast at first and slowly later. "String Beating" (Feel tab,
  100 % by default) sets how much of the second plane plays; at 0 % every partial fades in a straight
  line, for about half the CPU.
- **Strummer** ("Strummer" parameter):
  - *Strum Chords*: notes played together are strummed (down, up or alternating), with strum time, curve,
    level falloff and how many strings an up stroke reaches. Late notes of a chord join the stroke.
  - *Pattern*: hold a chord and a pattern strums it in time with the host (nine built-in patterns, swing);
    with the transport stopped it runs at the last tempo.
  - *Strum Voicing*: "Notes as Played", or "Guitar Chord Shapes": hold any chord (three notes are enough)
    and it is played as a guitarist would, with muted strings. On a seven-string or a nine-string the
    shapes use the six highest strings and mute the rest.
  - Stroke keys right after the articulation keyswitches (base + 10 to 13): down stroke, up stroke, chuck
    (muted strings), mute.
  - "Lookahead (DAW playback)" adds 30 ms latency (reported to the host) so strums are centred on the
    beat and humanising can move notes earlier. Chord gathering uses the time left before the
    first stroke. With a 28 ms strum and Humanize off, that gives 16 ms. Later notes can
    join the stroke in progress.
- **Built-in amp and cabinet** (both off by default; the main use is the clean DI into your own amp
  plugin): voicings Clean, Crunch, High Gain and Bass, with gain, bass, mid, treble and level; cabinets
  1x12 Open, 4x12 Closed, 4x10 Bass, 1x15 Bass, or your own impulse response (mono or stereo WAV, up to
  0.5 s). Type its path under "IR file" and press Load. An empty path or failed load clears
  the user cabinet and passes the signal through. Neither amp nor cabinet adds latency.
- **String model:** two sounds of the same strings, switched with the "String Model" setting.
  Waveguide (default): light on CPU, with bridge coupling and sympathetic ringing. Modal: every
  partial tuned and damped exactly, about four times the CPU, no sympathetic ringing yet. The two
  agree in level, decay and brightness within about 2 dB.
- **Pickups:** the Sound tab shows the magnetic pickups on the selected instrument.
  Dual pickups have Bridge, Both and Neck positions. The three centre host automation
  values all play Both on these instruments. Serotine has one fixed split coil.
- **Presets:** choose an instrument first. The header lists its factory sounds and displays
  Custom when none match. Tuning is independent. A preset sets the sound (pickups, plucking,
  strummer, amp and cabinet). Sound controls omitted from the preset return to their defaults,
  including per-string levels, damping and detune. Input settings, capo, string model and view
  preferences stay as set. Presets are plain TOML files in `presets/`.
  The same presets come as files in the download's `presets/` folder, for hosts that list presets
  themselves: copy `presets/vst3/Wingfret` into `~/.vst3/presets/` for the VST 3 plugin (standard
  `.vstpreset` files), or point a host that loads saved plugin state at `presets/clap/` (in Spinus:
  right-click the channel's name, Preset files, Add a folder of its preset files). Loading one sets
  the same parameters as the menu and leaves the rest alone.
- **Piezo:** "Piezo Mix" blends the under-saddle piezo into the main output; it also has its own output.
- **Outputs:** main (stereo or mono), one per string and the piezo, as auxiliary outputs.
- **Controllers:** mod wheel (CC 1) = vibrato, CC 4 = palm mute amount, CC 64 = sustain (let notes ring), pitch wheel
  bends the last note (2 semitones by default).
- **MPE** and **MIDI guitar** (one channel per string) modes are under Input Mode.
- **Instrument window** ([Wren](docs/images/wren.png), [Tawny](docs/images/tawny.png)): the instrument drawn to scale, showing what is played where. "Left-Handed View" mirrors it. Click a fret to keep the hand in that position; click the
  nut or right-click to return to automatic fingering.

Offline: `cargo run --release -p wingfret-cli -- play tests/clips/m2-01-palm-mute-chug.toml -o chug.wav`.

Performance scripts keep the original keyswitch base of 24 where it fits. Instruments with
an open string below MIDI 38 default to 0. Set `keyswitch_base` explicitly to override it.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).

## Logo

`design/logo/`: the logo for dark backgrounds (`wingfret-logo.svg`), for light ones
(`wingfret-logo-ink.svg`) and a simplified icon for 16 to 64 px (`wingfret-icon.svg`, with PNGs).
Colours follow `docs/palette.md`. They are built by `design/tools/make_logo.py` from the owner's concept (`concept.jpg`, the wing),
the Wren body outline and a feather headstock.

