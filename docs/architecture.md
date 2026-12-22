# Wingfret Guitars: physically modelled guitar and bass plugin

Name: **Wingfret Guitars** (short: Wingfret). Target: Linux first. Rust, using a maintained fork of nih-plug (nice-plug or equivalent; see 9.1). Exports CLAP and VST3. Licence: GPLv3.

Primary use: a clean, instrument-level DI source feeding an external amp or capture plugin. A basic built-in amp and cabinet (bypassed by default) cover testing and simple use without external plugins.

## Revision history

**Revision 7**
- Name: Wingfret Guitars. Crates renamed `wingfret-*`.
- Instrument names: Wren (6), Kestrel (7), Noctule (9), Tawny (4-string bass), Vesper (5-string bass). "Songbird" replaced by "small-bird wing" (Songbird is another brand's model name).
- Vesper (5-string bass) gets its own bat-wing shape: elongated, swept, with a slanted trailing edge, so it no longer shares the Noctule's outline.
- Built-in amp/cab is no longer "testing only": it is a simple, usable rig for players without external amp plugins, bypassed by default. Added a cabinet IR loader.

**Revision 6**
- Multiscale (fanned frets) added to the instrument definition and engine: per-string scale length, neutral fret, angled pickups (per-string pickup distance), slanted bridge.
- Drawing rules: real-world units, headstocks as separate vector assets anchored at the nut, horizontal fretboard with rotatable bodies, left-handed mirror option.
- Milestones: code-drawn fretboard at M2, vector bodies and headstocks at M6.
- Name availability check added before release.

**Revision 5**
- Added section 15, visual design: wing theme, one wing type per instrument, body outlines as vector assets, neck and fretboard drawn from the instrument file, IP rules for instrument shapes.

**Revision 4**
- Let-ring and sustain no longer allow two notes on one string; they only skip damping on note-off. The fingering solver spreads notes across strings and steals the oldest ringing string.
- Added tail voices so crossfades on a retaken string have a voice to fade into.
- Live mode humanising is delay-only; keyswitches and CCs go through the scheduler with notes.
- Voice culling is whole-instrument only (per-string culling would cut sympathetic ringing).
- Added idle string damping (free or muted unplayed strings).
- A rigid bridge sits in the per-sample loop from M0, so coupling is not bolted on later.
- Humaniser seeded from song position and note, so bounces are reproducible from any start point.
- Instrument file validation and clamping on load; capo defines fret position 0; instrument preset is not automatable.
- Pitch tests use overtone-based estimation with a ±1 cent pass mark.
- Only the reference pitch is adjustable. Microtuning is unsupported.

**Revision 3**
- Bends, vibrato and whammy change **tension (wave speed)**, not vibrating length. Fretting sets length; the engine derives pitch from both. Removed the duplicate `set_pitch` / `set_vibrating_length` controls.
- **String coupling and body feedback run inside the bank's per-sample loop**, not as a stage after it. Coupling is defined through bridge admittance everywhere.
- **Body placement corrected**: magnetic pickups read string motion only; the body affects electric tone through bridge coupling (decay). Piezo and mic outputs read the bridge/body.
- **Fingering runs before strum scheduling** (strum direction needs string order).
- **Input modes split**: MPE (dynamic channels, per-note expression), MIDI guitar mode (fixed channel per string), CLAP note expressions.
- **Continuous fret position** in events, so fretless and slides are expressible.
- Added: delay-line sizing, blow-up guard, fixed parameter layout, state versioning, tuning reference and microtuning (microtuning later removed in revision 4), muted strings and chucks in the strummer, stereo-capable output layout, CI with validators, calibration check.
- VST3 moved to M1 (both formats ship). Future-instrument hooks moved into their own section (14).

**Revision 2**
- Absolute pick/pickup positions (metres from bridge); bank-level engine interface; maintained framework fork; licensing decided (GPLv3); scheduler; lookahead; chord-level fingering; MIDI rules; tuning compensation; voice crossfade; coupling stability; DI calibration; fretless; localized palm mute.

## 1. Goals

- Physically modelled (no samples): 6, 7 and 9-string guitars; 4 and 5-string basses (fretless optional).
- Input: keyboard MIDI with auto-fingering, MPE, and MIDI guitar mode (channel per string).
- Techniques: normal, palm mute, bends, slap/pop, hammer-on/pull-off, slides, vibrato, whammy, harmonics, tapping, dead/ghost notes, tremolo picking, let-ring.
- Adjustable pick/pluck position and pickup position, with pickup models.
- Strummer with chord detection, voicings (including muted strings), chucks, patterns.
- Pluggable string engine: waveguide first, modal later, same interface.
- Low CPU, no allocation or locking on the audio thread, never unstable.
- Output calibrated to behave like a real instrument into an amp or capture plugin.

## 2. Principles

1. **Everything is a string.** Guitars and basses differ only in data (count, tuning, scale, gauge, pickups, fretted or fretless).
2. **Performance layer is separate from sound layer.** Input, fingering, articulation and strumming produce *performance events*. Engines only consume those events.
3. **Engines expose string state, not final sound.** Pickups read the strings at requested positions; bridge and body outputs come from the bank's coupling stage.
4. **Physical quantities, one source of truth.**
   - Geometry: metres from the bridge.
   - Vibrating length: set only by fretting (nut, fret, or continuous stop position).
   - Pitch: derived from length and tension. Bends, vibrato and whammy change tension.
   - The engine converts metres to a fraction of the current length, then to delay samples.
5. **Anything with feedback lives inside the per-sample loop** (string loops, coupling, body feedback). Stages after the bank are feed-forward only.
6. **Core is plain Rust with no plugin dependencies**; runs in a CLI that renders WAVs for testing.
7. **Data-driven instruments** (TOML), versioned.
8. **Real-time safe.** All memory preallocated at `prepare()` to fixed maximum capacity; instruments swapped without allocating on the audio thread.

## 3. Workspace layout

```
wingfret/
  crates/
    wingfret-core        DSP primitives, StringBank trait, waveguide engine,
                         coupling/bridge/body, pickups, noises, safety, optional amp/cab
    wingfret-instrument  Instrument definitions, TOML loading, schema versioning/migration
    wingfret-perform     Input normaliser, fingering solver, strummer, humaniser,
                         scheduler, articulation state, patterns
    wingfret-plugin      Plugin shell (maintained nih-plug fork), params, GUI
    wingfret-cli         Offline renderer, benchmarks, test tools
  instruments/           *.toml (guitar6, guitar7, guitar9, bass4, bass5, ...)
```

Dependency direction: `plugin -> perform -> core`, `perform -> instrument`, `core -> instrument` (types only). `core` never depends on `perform`.

## 4. Signal and event flow

```
Host MIDI / MPE / note expressions (+ transport, tempo)
   |
InputNormaliser   -> notes (pitch, vel, string?), per-note expression, CC, pedal, keyswitch
   |
FingeringSolver   chord-level and note-level -> (string, continuous fret position)
                  MIDI guitar mode: string from channel, position from pitch
   |
[ Strummer / PatternPlayer ]   orders the fingered chord by string, schedules strokes
   |
Humaniser         timing (delay-only in live mode), velocity, pick direction jitter (seeded RNG)
   |
Scheduler         sample-accurate queue for notes AND keyswitches/CCs, fixed capacity;
                  events may land in later blocks
   |
ArticulationState -> PerformanceEvent stream (see 6)
   |
StringBank  ---------------------------------------------------------------
|  per-sample loop, all strings (SoA):                                   |
|    string waveguides (length from fretting, wave speed from tension)   |
|    <-> bridge admittance / body feedback  (coupling, sympathetic ring) |
|    nonlinear fret/finger collision (oversampled locally)               |
|  outputs: string displacement/velocity at tap positions,              |
|           bridge force, body radiation signal                          |
--------------------------------------------------------------------------
   |                         |                         |
Magnetic pickups        Piezo pickup            Mic model (future)
(read string taps)      (bridge force)          (body radiation)
   +-------------+-----------+
                 |
NoiseGen          fret, slide squeak, pick, release, buzz (mixed per output)
   |
Output calibration (instrument-level trim, DI shaping)
   |
Safety (NaN/runaway detection, limiter)
   |
Main out (mono DI, stereo-capable) + per-string aux outs + built-in Amp/Cab (bypassed by default)
```

## 5. Core types

### 5.1 StringBank trait (bank-level)

```rust
pub trait StringBank {
    fn prepare(&mut self, sample_rate: f32, max_block: usize, caps: &Capacity, inst: &InstrumentDef);

    // per-string control (index = string)
    fn set_stop(&mut self, s: usize, stop: Stop, glide: Glide);        // fretting: sets vibrating length
    fn set_tension(&mut self, s: usize, ratio: f32, glide: Glide);     // bend, vibrato, whammy (pitch ratio)
    fn excite(&mut self, s: usize, e: &Excitation);
    fn damp(&mut self, s: usize, d: &Damping);                         // palm mute, finger mute, dead note
    fn set_idle_damping(&mut self, s: usize, muted: bool);             // unplayed string free to ring or hand-muted
    fn set_harmonic(&mut self, s: usize, node: Option<f32>);           // fraction of vibrating length
    fn crossfade_out(&mut self, s: usize, ms: f32);                    // old note on a retaken string
    fn reset(&mut self, s: usize);                                     // safety reset

    // render: tap positions in metres from the bridge
    fn process(&mut self, taps_m: &[f32], out: &mut BankOutput);       // string taps, bridge force, body signal
    fn is_silent(&self) -> bool;                                       // whole-instrument culling only
}

pub struct Stop {
    pub position_frets: f32,     // continuous: 0.0 = open (or the capo fret), 5.0 = 5th fret, 5.3 = fretless between
    pub termination: Termination, // HardFret | Finger | Open
}
```

- **Length vs tension**: `set_stop` changes vibrating length (and so where taps fall as a fraction of the string). `set_tension` changes wave speed only; tap and pick positions stay put. Total pitch = f(length, tension, stiffness, intonation).
- **Coupling and body** are internal to `process` and run per sample (see 8.3). There is no separate `bridge_force()` call. From M0 a rigid bridge occupies this place in the loop, so later coupling replaces it instead of being added around it.
- **Capo**: fret position 0 means the capo fret when a capo is set; lengths are measured from there.
- **Harmonic nodes** are fractions of the vibrating length (12th fret harmonic = 0.5), because harmonics follow the string's length. Excitation and pickup positions are metres from the bridge, because the hands and pickups stay put physically.

### 5.2 Capacity and delay-line sizing

`Capacity` is computed once from the worst case and fixes all allocations:
- Max delay length = from the **lowest possible pitch** across all loadable instruments: lowest tuning, drop tunings, detune, and the deepest whammy dive (e.g. -24 semitones), at the **highest supported sample rate**, plus fractional-delay and filter margin.
- Max strings: 12 (headroom for 9-string and future 12-string courses).
- Tail voices: one per string, so the old note on a retaken string can crossfade out while the new note starts.
- Max taps (pickups x coils), max scheduled events, max noise voices.

### 5.3 Excitation

```rust
pub struct Excitation {
    pub position_m: f32,      // metres from the bridge
    pub velocity: f32,
    pub kind: ExcitationKind, // Pick{stiffness,thickness,direction}, Finger{flesh}, Thumb(slap), Pop, Tap, Hammer
    pub contact_ms: f32,
}
```

### 5.4 Instrument definition (TOML)

`schema_version`, string count, tuning (MIDI notes), per-string gauge/tension/stiffness/material, scale length (single value, or **per string for multiscale**, with a **neutral fret** where the fan is perpendicular), fret count (0 = fretless), default termination, action height, intonation/compensation per string, pickup list (position from bridge at the treble and bass ends, so pickups can be **angled**; type; wiring), bridge/body preset, body and headstock asset names, MIDI conventions (octave offset), default articulation map. Capo and alternate tunings are overrides. Older schema versions are migrated on load.

**Multiscale**: every string has its own scale length; fret positions per string follow from it. Pickup distance from the bridge is interpolated per string between the pickup's treble-end and bass-end positions, so an angled pickup gives each string its own tap position. The engine already works in metres per string, so multiscale is data only.

**Validation**: every value is range-checked and clamped on load (off the audio thread), with warnings shown in the GUI. A bad file must never produce unstable filters or a delay line larger than capacity.

## 6. Performance events (the contract between layers)

```rust
enum PerformanceEvent {
    Pluck   { string: u8, position: f32, velocity: f32, excitation: Excitation },
    Release { string: u8, mode: ReleaseMode },               // lift, mute, let-ring
    Legato  { string: u8, to_position: f32, kind: Hammer|Pull|Slide, speed: f32 },
    Bend    { string: u8, semitones: f32, curve: BendCurve }, // incl. pre-bend, release
    Vibrato { string: Option<u8>, depth: f32, rate: f32 },
    Whammy  { semitones: f32 },                               // all strings
    Damp    { string: Option<u8>, amount: f32 },              // palm mute continuous
    Harmonic{ string: u8, node: f32, kind: Natural|Pinch|Tapped },
    Tap     { string: u8, position: f32, velocity: f32 },
    Dead    { string: u8, velocity: f32 },                    // includes chucks
    IdleMute{ string: Option<u8>, muted: bool },              // unplayed strings free or hand-muted
    SetCapo(u8),
    Sustain(bool),                                            // pedal: let-ring all
}
```

`position` is continuous fret position. Fretted instruments snap to whole frets; fretted slides step fret by fret (with per-fret click), fretless slides glide.

Tremolo picking is not an event: the performance layer generates repeated `Pluck` events with a velocity and direction pattern.

Technique to engine mapping:

| Technique | Mechanism |
|---|---|
| Palm mute | Localized loss element near the bridge (bidirectional waveguide), plus mild loop lowpass |
| Bend / vibrato / whammy | Tension change (wave speed), smooth; length and tap positions unchanged |
| Hammer-on / pull-off | Stop change without re-exciting; small excitation for hammer |
| Slide | Stop change: stepped (fretted) or continuous (fretless), plus slide noise |
| Slap / pop | Excitation kind with nonlinear string-fret (or string-fingerboard) collision |
| Harmonic | Node damping at a fraction of length; excite near node |
| Tap | Stop and excite in one event; legato continuation |
| Dead / ghost / chuck | Short, heavily damped pluck; strum of fully muted strings |
| Let-ring / sustain pedal | Skip damping on note-off; a string still plays one note at a time (fingering spreads notes across strings) |
| Idle string muting | Light damping on unplayed strings; controls sympathetic ringing and muted strings in strums |

## 7. Performance layer

### 7.1 Input modes
- **Keyboard**: plain notes; fingering solver chooses strings.
- **MPE** (lower zone, master channel 1): channels are assigned per note dynamically (not per string). Per-note pitch bend, plus the master channel's bend, bends the note's string. Fingering solver still chooses strings. Not yet: per-note pressure and slide (CC74) (planned targets: damping/vibrato and configurable), the upper zone, and per-channel controllers (CCs act on every note).
- **MIDI guitar mode**: fixed channel per string (configurable base channel); string from channel, fret position from pitch; per-channel bend maps to that string.
- **CLAP note expressions**: tuning bends the note's string. Pressure, brightness and the others are not used yet (planned: the same targets as MPE).

### 7.2 MIDI mapping rules
- Octave convention: guitars sound an octave below written; configurable per instrument.
- Out-of-range notes: configurable, default ignore with a UI indicator; optional octave-fold.
- More simultaneous notes than strings: drop the lowest-priority note (configurable), indicated in the UI.
- Sustain pedal (CC64) = let-ring (no damping on note-off); other CCs mappable (MIDI learn).
- Keyswitches and CCs are timestamped and scheduled with the notes, so a delayed note keeps the articulation that was active when it was played.
- Pitch wheel in keyboard mode: bends the most recent note's string (default), all sounding notes, or none. Bending open strings is off by default (whammy still affects them). Bend range configurable.

### 7.3 Tuning reference
- Adjustable reference pitch (default A4 = 440 Hz). Equal temperament only.
- No microtuning. Pitch comes from a single function mapping stop position to frequency, so microtuning could be added later by replacing that function.

### 7.4 Fingering solver
Runs before strum scheduling. Two entry points:
- **Chord solver**: joint assignment for all notes in a chord or strum. Cost: hand span, avoiding muting neighbours, open-string preference, position bias. Outputs which strings are played, muted (x) or untouched.
- **Note solver**: sequential, causal, tracks hand position; infers legato from overlap, gap and velocity.
- **Let-ring / sustain**: notes that are still ringing count as occupying their string. The solver prefers free strings so notes keep ringing; when none are free, it steals the oldest ringing string.

Weights are data-driven. Manual fretboard override from the UI.

### 7.5 Latency and lookahead
- **Live mode**: causal, zero added latency.
- **Lookahead mode**: DAW playback only; the plugin reports a fixed latency so the solver sees upcoming notes. Switching mode notifies the host of the latency change.

### 7.6 Strummer
- Chord detection from held notes; chord and voicing library per string count.
- Uses the chord solver's result, ordered by string, for stroke direction.
- Voicings can include **muted strings**, which sound as dead strings in the strum.
- **Chucks**: strum of fully muted strings (keyswitch, pattern step or velocity zone).
- Strum speed, direction, spread curve, velocity falloff, jitter, alternating strokes, pattern playback synced to host tempo.

### 7.7 Humaniser
Timing and velocity randomisation, alternating pick direction, per-note variation of noise and pick position.
- **Live mode**: timing jitter is delay-only (the plugin cannot play a note before it arrives). Early and late jitter needs lookahead mode.
- **Reproducible**: the random value for each note is derived from its song position, pitch and a user seed, not from a running RNG. A bounce sounds the same wherever playback starts.

### 7.8 Scheduler
Fixed-capacity, sample-accurate event queue for notes, keyswitches and CCs. Strums, humanised timing and patterns schedule events into future samples, possibly in later blocks. Articulation changes are ordered with the notes they belong to. Handles transport start/stop, loops and jumps (flush or re-sync), and all-notes-off/panic.

### 7.9 Articulation control
Sources: keyswitches (configurable), CCs, velocity zones, UI toggles. State machine holds the mode (normal, palm mute, slap, pop, harmonic, tap, dead) per string or global.

## 8. Sound layer

### 8.1 Waveguide engine (first)
Bidirectional waveguide (two delay lines) so excitation and taps at any position are exact and localized loss (palm mute) is possible. Fractional delay (Thiran allpass or Lagrange), frequency-dependent loss (a first-order shelf: low partials decay in `t60_low_s`, the highest in `t60_high_s`, the rate halfway at `loss_corner_hz`; its low-frequency delay is capped), stiffness dispersion (an allpass chain at the nut end of the loop, where the wave turns; stronger for bass). A pluck warms the loop filters with the wave that would have entered them, so the wave does not step into them. The pluck's apex is rounded by a triangle kernel covering the contact and the distance the wave runs while the string slips off (release time times wave speed); the modal bank applies the same kernel to its modes (sinc squared).

- **Length vs wave speed**: the stop sets the physical length; tension sets wave speed; the delay in samples = length / wave speed x sample rate. Tap and pick positions are converted to fractions of the current length, so they stay physically fixed through bends.
- **Termination types**: hard fret (rigid reflection), finger (soft, lossy reflection; fretless "mwah"), open (nut).
- **Tuning compensation**: subtract loop filters' phase delay from the delay length. Per-string intonation compensation (saddle compensation, stiffness sharpening, fretting-pressure sharpening).
- **Nonlinear extras** (switchable, locally oversampled): string-fret/fingerboard collision (required for slap and fret buzz), tension modulation (pitch glide on hard plucks; built as a decaying tension offset set by each pluck in the engine, the same for both string models).
- **Two planes of vibration**: `Banks` runs each string model twice. The second copy is the plane along the frets: 0.15 of the first plane's level, detuned 0.1 Hz (open string, sign and size varied per string), 1.3 times the decay time, no fret contact, picks and fingers only. The planes are summed before the pickups and scaled back to one plane's level. Off (one plane) at "String Beating" 0.

### 8.2 Modal engine
Bank of damped resonators with mode shapes; heavier but more accurate for slap, body coupling and inharmonic basses. Same `StringBank` interface (`ModalBank`; `Banks` holds both and switches at run time without allocating).

- Mode `k` has shape `sin(k pi u)` and frequency `k f1 sqrt((1 + B k^2)/(1 + B))`; each is one complex pole (real part: displacement amplitude, imaginary part: velocity). Modes stop at 160 or 16 kHz.
- Decay per mode is the waveguide's loop loss evaluated at the mode's frequency, so both models share the decay data; palm and harmonic touch are point dashpots (`2 r f1 sin^2(k pi u)` extra decay rate per mode). In the waveguide the dashpot integrates velocity on the displacement waves, and the bend its point held when it came on fades at that same rate; a harmonic's finger or a pinch's thumb is set before the pluck, which is then shaped around it.
- Plucks project the rounded triangle onto the modes; strikes (slap, pop) give modal velocities. Fret collisions move the string back with the least change of potential energy (passive by construction).
- Bridge rigid for now: no bridge coupling or sympathetic ringing (the waveguide has them).

### 8.3 Bridge, coupling and body (inside the per-sample loop)
- Each sample, every string's bridge force drives a shared **bridge admittance** model (a small modal bank). The bridge motion is fed back into every string's bridge termination.
- This single mechanism produces sympathetic ringing, string-to-string coupling, and body-dependent decay.
- For solid-body electrics the admittance is small and mostly affects decay and sustain; for future acoustics it is large and also produces the body radiation signal.
- Stability: the admittance must be passive (energy-dissipating). Tests check energy never grows.

### 8.4 Voice handling
- One note per string, always (physically a string cannot play two pitches). Let-ring and sustain only skip damping on note-off.
- A new note on a sounding string moves the old note into that string's **tail voice**, which crossfades out over a few milliseconds (no click).
- **No per-string culling**: bridge coupling keeps every string slightly excited, and culling individual strings would cut off sympathetic ringing. All strings run while anything sounds (waveguides are cheap); the whole bank is skipped only when `is_silent()`.
- **Idle damping**: unplayed strings can be free (sympathetic ringing) or hand-muted (light damping); set per string by the performance layer and the strummer.

### 8.5 Outputs from the bank
- **Magnetic pickups**: read string displacement/velocity at taps. Comb filtering from position, aperture width, coil resonance lowpass, humbucker as two taps with phase, selector and coil split. No body filter in series: body influence arrives through the strings.
- **Piezo**: reads bridge force.
- **Mic** (future): reads the body radiation signal.

### 8.6 Noises
Fret noise, slide squeak (stepped clicks when fretted), pick attack, release thump, buzz. Parametric (shaped filtered noise), not sampled.

### 8.7 Output calibration (for amp and capture plugins)
- Output trim so a typical played note peaks around a real instrument-level signal (target level documented, default configurable).
- Pickup resonance and realistic high-frequency roll-off: amp captures expect a pickup-shaped signal.
- Bass: correct low-end weight; avoid excess sub content.
- "DI shaping" control (tilt/resonance) to match different capture styles.
- **Open item**: compare the default DI level with the input calibration of external amp captures.

### 8.8 Safety
- Detect NaN, infinity and runaway energy per string each block; reset that string (and the bridge model if needed) without affecting others.
- Output safety limiter (transparent at normal levels).
- Denormal flush.

### 8.9 Built-in amp and cabinet
A simple, usable rig for testing and for players without external amp plugins. Bypassed by default, because the main path is the clean DI into an external amp or capture plugin.
- **Amp**: a few voicings (clean, crunch, high gain, bass), gain, three-band tone, level. Oversampled drive stage.
- **Cabinet**: a few built-in cabinet responses plus a **user IR loader** (mono/stereo WAV). IRs load off the audio thread into preallocated memory; partitioned convolution keeps CPU and latency low.
- Kept deliberately small: no pedalboard, no amp modelling beyond this.

## 9. Plugin shell

### 9.1 Framework
Each plugin adapter uses `nice-plug` directly. Keep the adapters independent of one another.
Electric guitars and basses continue to share `wingfret-plugin`. Acoustic instruments use
`wingfret-acoustic-plugin`. Each adapter translates host layouts and events into the engine's
own types so the same engine can run in a headless renderer.

### 9.2 Licensing (decided)
Open source under GPLv3. CLAP and VST3 both ship from M1. Keep dependencies GPLv3-compatible.

### 9.3 Parameters (fixed layout)
Plugin parameters cannot change with string count, so the layout is fixed:
- Global: instrument preset (not automatable, since swapping instruments takes time; the list depends on the plugin entry: Wingfret Guitars or Wingfret Bass, two entries from one library), tuning preset, reference pitch, capo, pickup selector and levels, pick position, pickup positions, damping, strummer, humaniser, noise levels, output trim, DI shaping, built-in amp (bypass, voicing, gain, tone, level) and cabinet (bypass, IR choice, mix).
  The tuning preset is not a parameter: like the instrument, it lives in the saved state (see 9.5), so no factory preset carries it and changing it is a change of instrument, made off the audio thread. The per-string semitones beside it live there too; the per-string detune below is the fine tuning in cents.
- **Per-string: 12 fixed slots** (unused slots hidden in the GUI, ignored by the engine). Only musically useful per-string parameters are automatable (level, damping, detune); physical string data (gauge, material) comes from the instrument file and is not automatable.
- Changing instrument or string count is never done on the audio thread (see 9.5).

### 9.4 Audio outputs (fixed layout)
- Main out: stereo-capable bus; mono DI duplicated by default (future acoustic mic pairs use true stereo).
- Optional per-string aux outs: 12 fixed mono outs (host support varies).

### 9.5 State and presets
- State = `state_version` + instrument file reference (and an embedded copy, so projects survive missing files) + parameter state. Since version 2 it also names a tuning preset and carries whole semitones per string beside it; the instrument is stored as loaded and the one played is built from it under the tuning, never stored in its place. A version-1 session loads as Standard with no offsets.
- The editor's tuning controls change the state by a counted write, the write a host makes when it loads a project. The audio thread compares that counter with one atomic load per block and asks the builder thread for the instrument again; the engine is built from the saved state off the audio thread and swapped in by the handover, and the fretboard is read again from the same counter. A change the instrument cannot take is refused as a whole, with the reason, and neither the state nor the counter moves. Moving the instrument selector to another instrument and back starts from the built-in file in Standard; a project loaded again brings back the tuning it saved.
- Versioned state and instrument schema with migration, so old projects keep loading.
- Instrument files load off the audio thread into preallocated capacity and are swapped via lock-free handoff; old data is dropped off-thread.

### 9.6 GUI
Fretboard with live fingering (lock-free GUI/audio channel), articulation indicators, strummer and pattern editor, pickup controls. egui first. Visual design and instrument drawing follow section 15.

## 10. Real-time and CPU

- No allocation, locks or I/O on the audio thread; capacity fixed in `prepare`.
- Whole-instrument culling via `is_silent()`; no per-string culling (see 8.4).
- SIMD across strings (made possible by the bank-level interface), after correctness is proven.
- Per-block smoothing for slow parameters; per-sample smoothing for pitch-critical controls (bends, whammy, glides).
- Oversampling only around nonlinear stages.
- Sample-rate independence: all times and lengths derived from the sample rate in `prepare`.
- Engine dispatch happens per block; enum vs trait object makes no measurable difference.
- Waveguide polyphony is light; modal and FDTD are opt-in costs.

## 11. Testing and CI

- Offline renderer renders event scripts to WAV.
- Pitch accuracy across frets, bends, tunings, reference pitch and sample rates, including loop-filter compensation. Estimate pitch from the overtone series (low bass fundamentals are weak, so an FFT peak is unreliable). Pass mark: within ±1 cent of expected, excluding intentional intonation offsets.
- Voice tests: let-ring never plays two notes on one string; retaken strings crossfade without clicks.
- Humaniser tests: identical output when rendering from different start points.
- Validation tests: out-of-range instrument values are clamped and never destabilise the engine.
- Position tests: pickup tone does not shift during a bend; behaves physically across frets.
- Decay and spectral metrics per technique (metrics, not golden audio).
- Bridge/coupling stability: energy never grows; safety reset triggers on injected NaN.
- Capacity tests: lowest tuning plus deepest whammy at the highest sample rate fits in the delay lines.
- Fingering solver property tests (no impossible stretches, reproducible; chord solver and muted-string cases).
- Scheduler tests (cross-block strums, transport jumps, panic).
- State tests: old state and instrument versions load correctly.
- Benchmarks: CPU per string, full 9-string chord, worst-case strum.
- Real-time safety: allocator that panics on audio-thread allocation.
- Output level test: DI peak level within the target range.
- **CI**: build and test on every push; run clap-validator on the CLAP build and pluginval on the VST3 build.
- Listening checks: a fixed set of reference renders per milestone for by-ear comparison.

## 12. Milestones

- **M0**: workspace, `StringBank` trait, capacity sizing, bidirectional waveguide with length/tension split and absolute positions, rigid bridge inside the per-sample loop, offline WAV render, pitch and position tests, CI.
- **M1**: magnetic pickup model, 6-string instrument file, plugin shell (CLAP + VST3) with fixed parameter and output layout, MPE and MIDI guitar mode, output calibration, safety stage.
- **M2**: fingering (note + chord), scheduler, articulation state, palm mute, bends, vibrato, legato, MIDI mapping rules, tuning reference, code-drawn horizontal fretboard with live fingering.
- **M3**: noises, humaniser, voice crossfade, bridge admittance and coupling, harmonics, tapping, dead notes, sustain pedal, state versioning.
- **M4**: strummer, chord library with muted strings, chucks, pattern player, lookahead mode.
- **M5**: bass instruments, slap/pop with nonlinear collision, 7 and 9-string definitions (9-string multiscale), fretless with finger termination.
- **M6**: built-in amp with cab IR loader, per-string outputs, piezo output, vector wing bodies and headstocks, left-handed view, GUI polish, presets.
- **M7**: modal engine behind the same interface; compare against the waveguide.

## 13. Risks

- Realism of slap and palm mute needs listening and tuning, not just code.
- Fingering heuristics are subjective; keep cost weights data-driven.
- Framework maintenance: keep the plugin shell thin so it can be swapped.
- Per-sample bridge coupling costs CPU; keep the admittance bank small for electrics.
- Per-string outputs vary in host support.
- Amp/capture plugins may react strongly to DI level and tone; test against the target plugin.
- The built-in amp could grow in scope; keep it to the list in 8.9.

## 14. Future instruments: hooks built in now

**Fretless bass** (small): `fret_count = 0`, continuous stop position, `Finger` termination. Mostly sound tuning.

**Acoustic guitar** (larger, mostly sound layer). Already supported by the design:
1. **Courses** (12-string: paired strings per course); capacity already allows 12 strings. Events address strings; the fingering solver maps courses to string pairs.
2. **Bridge admittance** inside the per-sample loop (8.3); acoustics use a larger modal bank: top and back plate modes, air (Helmholtz) resonance.
3. **Body radiation signal** from the bank feeds a **mic model** (distance, angle, stereo pair) on the stereo-capable main bus; piezo already exists.
4. **Excitation kinds**: fingertip, nail, thumb, body tap. Nylon vs steel differ by string data (loss, stiffness), not code.

## 15. Visual design

### 15.1 Theme
Every instrument body is shaped like a wing. Each instrument uses a different wing type so they read as one family but are told apart at a glance.

| Instrument | Name | Wing | Character | Headstock |
|---|---|---|---|---|
| 6-string guitar | **Wren** | Small-bird wing | Rounded, friendly; one short horn; feather scallops along the lower edge | Single small feather |
| 7-string guitar | **Kestrel** | Falcon wing | One swept-back wing on the treble side, horn as the wingtip; rounded bass side; long overlapping feathers | Single long feather |
| 9-string guitar | **Noctule** | Bat wing (broad) | Headless; wide body, membrane stretched between bone-like points; deep scallops along a level lower edge; fanned frets | None (headless) |
| 4-string bass | **Tawny** | Owl wing | Broad and rounded, clearly wider than the guitars; one short horn, no treble horn; dense soft feather fringe | Broad rounded feather, slightly longer than the guitars' |
| 5-string bass | **Vesper** | Bat wing (swept) | Headless; narrower, elongated body swept toward the lower bass side; slanted trailing edge with three scallops; same horn style as Noctule | None (headless) |

Noctule and Vesper are the extended-range bat pair: related bat species, related but distinct shapes (broad vs swept).

### 15.2 How instruments are drawn
- **Body outlines** are vector assets (SVG paths, `crates/wingfret-plugin/assets/`), one per wing type, redrawn from the approved concept images (6-string, 7-string, 9-string, 4-string bass, 5-string bass). The concept images were references only: once redrawn (M6) they were removed, as the owner decided. `design/tools/trace_concept.py` records how the outlines were traced.
- **Headstocks** are separate vector assets (one per feathered instrument; none for headless), anchored at the nut.
- **Neck, fretboard, frets, strings, nut, bridge and pickups are drawn by code from the instrument file**: fret positions from scale length (per string for multiscale, with a slanted bridge line and fanned frets), string count and spacing from the definition, pickup positions (including angled pickups) from their distance from the bridge. The drawing always matches what the engine plays.
- **Real-world units**: body and headstock assets are drawn in millimetres. The GUI uses one scale (pixels per mm) for the whole instrument, so a bass body is proportionally larger next to its longer neck.
- Body assets carry anchor points (neck joint, bridge line, pickup area, outline bounds) so code-drawn parts line up with any body. The bridge anchor allows an angle for multiscale.
- **Orientation**: the main view is a horizontal fretboard (plugin windows are wide). Bodies and headstocks are designed to rotate, and a **left-handed** option mirrors the whole drawing.
- The instrument file references its body asset by name; user instruments can pick any of the five bodies.

### 15.3 Theme in the rest of the interface
Optional and later: feather-shaped fret inlays on the feathered instruments, membrane-vein inlays on the bat-wing pair, wing-shaped knobs and selector icons.

### 15.4 IP rules for instrument shapes
- Use original shapes and headstocks. Avoid existing logos and recognisable headstock profiles.
- Keep third-party instrument, plugin and maker names out of tracked files, including comments and examples. Keep calibration identities in local settings. Preserve dependency identifiers and required attribution.
- Use original outlines. Avoid symmetric split tails, pointed zigzag bodies and offset double cutaways with two horns.
- Feathered or scalloped edges do not make a familiar outline original; the outline itself must be distinct.
- Avoid model names already associated with other instrument makers.
- Compare final vector bodies against existing guitars before release; get a trademark review if distributing widely.
- Check the Wingfret name and each instrument name against existing audio products and instruments before release.
