# Changelog

All notable changes. Versions follow [Semantic Versioning](https://semver.org/): within 1.x, plugin IDs,
parameter IDs and saved state stay compatible.

## 1.0.0 (2026-12-09)

First release: two plugins, **Wingfret Guitars** and **Wingfret Bass** (CLAP and VST3, Linux x86_64,
glibc 2.35 or newer).

### Instruments
- Physically modelled strings, no samples. Guitars: Wren (6-string), Kestrel (7), Noctule (9,
  multiscale). Basses: Tawny (4-string), Vesper (5-string, low B). Instruments are TOML files.
- Fretless switch for any instrument: the fingertip stops the string (softer, faster-dying highs),
  slides glide instead of stepping over frets, the board is drawn without frets. Factory preset
  "Vesper Fretless".
- Two string models: Waveguide (default; bright, light on CPU, bridge coupling and sympathetic
  ringing) and Modal (smoother and darker, every partial tuned and damped exactly, about four times
  the CPU).
- Magnetic pickups (single coils and humbuckers, selector), an under-saddle piezo with its own output
  and a Piezo Mix, fret buzz, finger noise and string squeak.
- Every instrument plays at the same DI level.

### Playing
- Automatic fingering for single notes and chords, with a hand position that can be held from the
  window.
- Articulations by keyswitch: palm mute, legato (hammer-on, pull-off), slides, natural and pinch
  harmonics, tapping, dead notes, slap and pop (bass), vibrato, bends.
- Strummer: Strum Chords with down, up, chuck and mute stroke keys; Pattern mode in time with the
  host; Guitar Chord Shapes voicing; optional lookahead (30 ms) that centres strums on the beat.
- Humaniser, MPE, MIDI guitar mode (one channel per string), CLAP note tuning.

### Sound
- Built-in amp (Clean, Crunch, High Gain, Bass) and cabinets, or a user impulse response; both off
  by default, the main use being a clean DI into an amp or capture plugin.
- Outputs: main, one per string, and the piezo.
- Factory presets.

### Interface
- The instrument drawn to scale (wing bodies, feather headstocks), showing what is played where;
  left-handed view; every parameter in tabs.

### Fixed before release (from the code audit and the genre demos)
- The Tawny played 3.8 dB under the other instruments.
- Hammer-ons, pull-offs and replayed strings clicked through the piezo (waveguide).
- With lookahead, a chord change strummed the held chord again; Pattern mode strummed a chord one
  step late; humanised short notes could miss their note-off.
- Loading a project or preset while the plugin ran did not change the instrument or the impulse
  response.
- A flood of controller data could drop note-offs (hanging notes); hosts whose sample position
  drifts slightly could drop notes every block.
- A string that turned into NaN could silence the main output.
- MPE notes started without the master channel's bend.
- egui's bundled fonts (not GPL-compatible) replaced by GNU FreeFont.
