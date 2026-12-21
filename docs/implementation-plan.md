# Wingfret Guitars: implementation plan

Companion to `architecture.md` (revision 7). The architecture says *what* to build; this file says
*in what order*, what each step delivers, how it is checked, and which design points need attention before
code is written.

Status: draft, written 2026-12-08, before any code.

## 1. Review of the architecture

The design is solid and has already absorbed the hard lessons (length vs tension split, coupling inside the
per-sample loop, one note per string, fixed parameter layout, real-time capacity). The points below are
refinements and risks to settle while building, not reasons to change direction.

### 1.1 DSP points to settle in M0/M1

1. **Fractional delay under modulation.** Bends, vibrato, whammy and slides change the delay length every
   sample. A Thiran allpass produces transients when its coefficient moves quickly. Plan: Lagrange
   (3rd order) interpolation for the modulated read, and include its magnitude loss in the loop-filter
   tuning compensation. Keep Thiran as an option for static notes and compare in the pitch tests.
2. **Pitch reference for stiff strings.** With dispersion, partials follow `f_n = n·f0·sqrt(1 + B·n²)`.
   The pitch test fits `f0` and `B` to the measured partials (least squares) and compares `f0` to the
   target within ±1 cent. Low bass notes have weak fundamentals, so the fit uses partials 2..N.
3. **Bridge junction.** The bridge is a junction where all strings meet a shared admittance. To keep it
   passive, it is written as a scattering junction solved in closed form each sample (linear, so no
   iteration), not as a one-sample-delayed feedback (which can add energy). M0 uses the same junction
   code with a rigid (infinite-impedance) bridge, so M3 only swaps the admittance filter.
4. **Collision (slap, fret buzz) in a waveguide.** A waveguide only knows displacement at chosen points.
   Collision is evaluated at a small fixed set of contact points (frets just above the stop, the end of
   the fingerboard for slap), with local oversampling. This is the biggest realism risk in the design
   (already listed in section 13). If it does not sound right by M5, fall back to a short local
   finite-difference segment near the contact region, behind the same `StringBank` interface.
5. **Capacity numbers (worked out).** Lowest note: 5-string bass low B (30.87 Hz), minus a 24-semitone
   whammy dive = 7.72 Hz. At 192 kHz the loop is about 24 900 samples (about 12 450 per rail), plus margin.
   Round to 16 384 samples per rail, 12 strings + 12 tail voices: about 3 MB of `f32`. Trivial; no reason
   to size per instrument. Highest supported sample rate: 192 kHz.
6. **Humaniser seed when the transport is stopped.** Song position does not advance while stopped
   (playing live). Fall back to a running per-instance note counter in that case; reproducibility is only
   promised during playback.

### 1.2 Plugin and GUI points

1. **Framework.** nih-plug is in maintenance mode and points to community forks. The successor
   **nice-plug** (RustAudio, on Codeberg and crates.io, ISC licence, CLAP + VST3) is the default choice;
   confirm release activity when M1 starts. All framework code stays in `wingfret-plugin`.
2. **Vector assets in egui.** egui does not draw SVG paths on its own. Plan: parse body and headstock
   SVGs with `usvg` at load time and rasterise with `resvg` into a texture whenever the GUI scale changes
   (cheap, rare). The code-drawn fretboard, strings and pickups are drawn directly with egui shapes.
3. **Linux windowing.** baseview (used by the nih-plug family) uses X11; under Wayland the window goes
   through XWayland. That is the normal case for Linux plugins today; test in at least two hosts.
4. **Repository layout.** The workspace sits at the repository root (not in a `wingfret/` subfolder).
   The architecture file moves to `docs/architecture.md`.

### 1.3 Gaps the architecture does not cover yet

- **Reference test material.** Listening checks need a fixed set of MIDI clips (single notes, chords,
  riffs, bass lines, strums) stored in the repo, rendered by the CLI at each milestone.
- **Output level target.** Still open (8.7). NAM and TONE3000 captures record an input calibration level;
  pick the default DI peak level from what they expect, during M1.
- **Event script format** for the CLI renderer: plain TOML or RON describing timed performance events,
  plus a MIDI-file input so the same clips work in the CLI and in a DAW.

### 1.4 Concept art notes

- The concepts match section 15.1: Wren (one short horn, feather scallops), Kestrel (swept falcon wing on
  the treble side), Noctule (broad bat wing, level scalloped edge), Tawny (broad owl wing, dense fringe),
  Vesper (swept bat wing, slanted trailing edge, three scallops).
- The Noctule concept shows 6 saddles and a straight neck. That is fine: bridge, saddles and fanned frets
  are drawn by code from the instrument file.
- Noctule and Vesper share horn shapes on purpose; their body outlines must stay clearly different when
  redrawn as vectors (M6).

## 2. Working method

- Every milestone ends with: tests green in CI, a set of reference renders (WAV) for listening, and a short
  written note of what changed in the sound.
- Work is split into small pull requests, one topic each. Sound-changing PRs include before/after renders.
- Metrics, not golden audio, gate CI (pitch, decay times, energy, level, CPU). Listening is for judgement.
- Real-time safety is enforced by test (an allocator that panics on the audio thread) from M1.

## 3. Milestones

Each milestone lists deliverables, then the checks that must pass.

### Phase 0: repository bootstrap (small, first)

- Git repo, GitHub remote, licence (GPLv3), README, `.gitignore`, `rust-toolchain.toml` (stable),
  `rustfmt.toml`, Cargo workspace with the five crates as empty skeletons.
- Move architecture into `docs/`; keep `design/concepts/`.
- GitHub Actions: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test` on Linux.
- `CLAUDE.md` / `AGENTS.md` with the project rules (real-time safety, units, crate dependency direction).

Check: CI green on an empty workspace.

### M0: string engine foundations (CLI only, no plugin)

Deliverables
1. `wingfret-instrument`: minimal `InstrumentDef` (string count, tuning, scale length per string, gauge,
   tension, stiffness, loss), TOML loading, validation and clamping, `schema_version`.
2. `wingfret-core`:
   - `Capacity` computation (1.1.5) and preallocated buffers.
   - Fractional delay line (Lagrange 3, Thiran option), loss filter (one-pole/biquad with frequency-dependent
     decay), dispersion allpass chain.
   - Bidirectional waveguide string: stop (length) and tension (wave speed) as separate controls, smoothed
     per sample; excitation at a position in metres; taps in metres; tuning compensation.
   - `StringBank` trait and `WaveguideBank` (SoA, per-sample loop over all strings) with the bridge junction
     in the loop (rigid for now).
   - Denormal flush; NaN/runaway detection per string with reset.
3. `wingfret-cli`: render an event script (TOML) to WAV; `wingfret-cli pitch` and `decay` analysis tools.
4. Test instrument: `instruments/test6.toml` (plain 6-string, single scale).

Checks
- Pitch within ±1 cent across frets 0–24, all strings, 44.1/48/96/192 kHz, with and without dispersion.
- Bend of +2 semitones lands within ±1 cent; tap/pick positions in metres unchanged during bends.
- Changing pick position changes the spectrum as predicted (comb notches at the expected harmonics).
- Capacity test: lowest tuning + deepest dive at 192 kHz fits.
- Energy never grows with rigid bridge; injected NaN resets only that string.

Listen: plucked single notes and an open chord, rendered straight from string displacement.

### M1: first playable plugin

Deliverables
1. Magnetic pickup model: taps (single coil, humbucker as two taps), aperture, coil resonance lowpass,
   selector and coil split, angled pickups (per-string distance).
2. `instruments/wren.toml` (6-string), full schema for pickups.
3. Output calibration stage (trim, DI shaping tilt/resonance) and safety limiter. Settle the DI level target.
4. `wingfret-plugin` on nice-plug: CLAP + VST3, fixed parameter layout (globals + 12 per-string slots),
   stereo main out (mono duplicated) plus declared per-string aux outs (filled in M6).
5. Input: keyboard mode with a *naive* string choice (lowest free string that can play the note), MPE
   (per-note bend/pressure/CC74), MIDI guitar mode (channel per string).
6. Minimal generic GUI (parameter list) so the plugin is usable; the real GUI comes in M2.
7. CI: build the plugin bundles, run clap-validator and pluginval; panicking allocator test.

Checks: validators pass; no audio-thread allocation; DI level test; plugin loads in two Linux hosts.

Listen: the plugin played live in a DAW; first renders through NAM.

### M2: performance layer and fretboard

Deliverables: fingering solver (note and chord), scheduler (fixed capacity, cross-block, transport,
panic), articulation state and keyswitch/CC mapping, palm mute (localized loss), bends, vibrato,
legato (hammer/pull, stepped and continuous slides), MIDI mapping rules (octave, out-of-range,
too many notes, pitch wheel modes), reference pitch, code-drawn horizontal fretboard with live fingering
(lock-free channel), manual fretboard override.

Checks: solver property tests (no impossible stretches, deterministic); scheduler tests; legato does not
re-excite; palm mute decay metrics.

### M3: realism pass

Deliverables: parametric noises (fret, slide, pick, release, buzz), humaniser (seeded), tail voices and
crossfade, bridge admittance and coupling (sympathetic ringing), harmonics (natural, pinch, tapped),
tapping, dead/ghost notes, sustain pedal and idle string damping, versioned plugin state with
embedded instrument copy.

Checks: coupling energy never grows; retaken string has no click (spectral check); humaniser identical from
different start points; old state loads.

### M4: strummer

Deliverables: chord detection, chord/voicing library per string count (with muted strings), chucks,
strum direction/speed/spread/velocity curve, pattern player synced to host tempo, lookahead mode with
latency reporting.

Checks: strums cross block boundaries correctly; pattern sync across tempo changes and loops.

### M5: basses and extended range

Deliverables: Tawny (4-string bass), Vesper (5-string bass), Kestrel (7), Noctule (9, multiscale),
slap/pop with collision, fretless with finger termination, multiscale drawing (fanned frets, slanted bridge).
Two plugin entries from one library (see section 5): **Wingfret Guitars** (Wren, Kestrel, Noctule) and
**Wingfret Bass** (Tawny, Vesper), each with its own instrument selector, defaults and window size.

Checks: pitch tests on all instruments and on multiscale; low-end level/sub content checks for basses;
both entries pass clap-validator and pluginval; the guitar entry keeps its M1 IDs so existing projects load.

### M6: complete instrument

Deliverables: built-in amp (voicings, gain, 3-band tone, level, oversampled drive) and cabinet with
built-in responses and user IR loader (partitioned convolution), per-string outputs, piezo output,
vector wing bodies and headstocks (redrawn from concepts), left-handed view, GUI polish, factory presets.
Name/trademark check before first public release.

### M7: modal engine

Modal `StringBank` behind the same interface; A/B against the waveguide on the reference clips.

## 4. Suggested first release points

- **0.1 (after M2):** playable 6-string plugin with fingering, bends and palm mute. Enough to judge whether
  the sound is on the right track before the big realism work.
- **0.5 (after M4):** guitar with strummer.
- **1.0 (after M6):** all five instruments, GUI, amp/cab.

## 5. Decisions from the owner (2026-12-09)

- Repository: private `tuturu742/wingfret-guitars`, standalone (not part of Spinus Plugins), its own rules.
  Renamed to `wingfret-instruments` on 2026-12-21 (see [D01](platform/decisions.md)).
- Testing host: **Spinus DAW**.
- Work through **M2** before checking in; pull requests per milestone, continuing without waiting for merges.
- Concept images: use them to draw the vector bodies (M6); delete the originals once the vectors are done.
- No real DI recordings or amp captures yet. Freely licensed DI datasets to use for comparison (local
  only, never committed): GOAT (electric guitar DI, CC BY 4.0), GuitarSet (acoustic hexaphonic, CC BY 4.0).

- **String models (2026-12-09):** ship both the waveguide and the modal bank, chosen with the "String
  Model" setting (waveguide by default). Both sound usable and different; neither replaces the other.
- **Plugin entries (2026-12-09):** one engine and one plugin library, exposing two entries: Wingfret
  Guitars and Wingfret Bass (the framework's export macros take several plugin types). Not one plugin per
  instrument: a project must be able to switch instruments within an entry without losing settings or
  automation, and fixes ship once. Basses get their own entry for their defaults (pick position, finger
  plucking, slap/pop, output level), a wider window for the longer neck, and so bass players find it.
  - The guitar entry keeps the M1 IDs (`io.github.wingfret.guitars`, VST3 `WingfretGuitars1`); the bass
    entry gets new ones in M5. Plugin IDs are stored in projects: settle them before the first release.
  - Both entries share the fixed parameter layout, so the per-entry difference is defaults and the list
    of instruments in the selector.
  - Browsing individual instruments is handled with presets, not extra entries.

## 6. Implementation notes (what was decided while building)

### M0
- **Fractional delay:** third-order Lagrange only. Its central interval is passive, it is smooth under
  modulation, and the pitch tests pass to 0.001 cent, so Thiran was not needed.
- **Folded loop:** one delay line per string holds both travelling waves (nut inversion folded away,
  second half stores the negated left-going wave). All loop filters and the bridge junction sit at the
  bridge end.
- **Position mapping over the whole loop:** pick and tap positions are mapped over buffer *plus* filter
  delay (bridge in the middle of the filter section). Mapping over the buffer alone shifted the phase of
  each partial along the string and filled in pick-position notches (found by the notch test).
- **Dispersion:** cascade of 1–16 first-order allpasses (one per `1.25e-5` of B), coefficient fitted
  by least squares to the stiff-string series at partials 2–80 below 3 kHz, within a budget of a quarter
  of the loop. Redesigned every 0.15 semitone of pitch change (about 8 µs), with the coefficient ramped
  over 32 samples so glides do not click. It sits at the fold (the nut end): the cell the right-going
  wave turns into the left-going one is run through it in place, so the bridge pickup and the bridge
  force see a fully dispersed wave. At the bridge (the first design, 8 stages, partials up to 20) a low
  bass string came out nearly harmonic and the pickup sat inside the filter's stretch: the bass was a
  pulse train ("farty"). The >500 Hz envelope's modulation at f0, low E on a bass: Ample Metal R
  -10.6 dB, modal -9.9, waveguide at the bridge -4.1, at the fold -8.5. Partials within 21 cents up to
  n = 30. Points that fall in the fold's stretch (pick, touch, next-fret contact) are moved just out of
  it or mirrored about the middle of the string.
- **Analysis crate:** analysis and rendering live in `wingfret-cli` (library + `wingfret` binary), so tests
  and the CLI share them. No extra crate.
- **Performance (first measurement, unoptimised, no SIMD):** 6 strings render at about 90x real time at
  48 kHz.

### M1
- **Framework:** nice-plug 0.4.2 (crates.io, ISC; VST3 through the MIT `vst3` crate). Bundled with
  `cargo xtask bundle wingfret-plugin` (nice-plug-xtask).
- **Engine in `wingfret-perform`:** performer + bank + pickups + output live in `Engine`, free of framework
  code, so the plugin shell is ~200 lines and the CLI tests drive the same code.
- **Pickups:** velocity at the taps (coil per tap, humbucker = two taps summed), aperture as a lowpass at
  `0.443 * wave_speed / width`, coil resonance as a resonant lowpass. Magnetic sensitivity per string scales
  with the square root of the gauge (thin plain strings carry less steel); without it the treble strings were
  ~8 dB louder than the bass strings.
- **DI level:** a medium-hard single note on the bridge pickup peaks at about -16 dBFS; a hard full strum
  near -4 dBFS. Tested (`di_level_is_calibrated`). Still to compare against real NAM/TONE3000 capture input
  expectations once the owner has captures.
- **Instrument parameter postponed to M5:** a one-choice enum has an empty range (normalised default NaN),
  which clap-validator rejects.
- **Sample rates:** capacity is sized for max(192 kHz, actual rate); any rate up to 768 kHz activates.
- **Subnormals:** after the bank goes silent, pickup and output filters are reset and processing stops; tiny
  outputs are flushed to zero (clap-validator checks for subnormal output).
- **Validation:** clap-validator 36/36 applicable tests pass (debug build with allocation assertions and
  release); pluginval strictness 8 passes on VST3. An allocation-counting test covers the engine.
- **CPU:** 6 strings through the full engine at 48 kHz use ~1.1% of one core (90x real time).
- **Spinus:** Spinus has no command-line plugin rescan, so loading in Spinus needs one rescan in its window.

### M2
- **Fingering solver** (`wingfret-perform::fingering`): note solver (causal, tracks the hand) and chord
  solver (joint assignment, depth-first with branch-and-bound, 50k-node budget, no allocation). Costs come
  from a `[fingering]` table in the instrument file (all fields optional, clamped on load): comfortable span in
  millimetres along the neck (105 mm, about four frets at the nut on 25.5"), hand move per fret, height on
  the neck, open-string bonus, cutting a ringing string, stealing a held one, muted inner strings, legato
  same-string bonus. Stretches beyond 1.3x the span are rejected as unplayable; the chord then falls back
  to placing what fits (the rest is dropped and counted).
- **Chords vs single notes:** notes that arrive at the same sample are one chord (keyswitches and CCs in
  the same batch are applied first, whatever order the host sent them in). Live keyboard chords are
  placed note by note against the held strings.
- **Scheduler** (`wingfret-perform::scheduler`): fixed capacity (1024), sorted by sample, stable for equal
  times, events can be queued into later blocks. Transport stop/jump/loop drops future note-ons and
  delivers future note-offs and controllers at once; panic clears everything. The plugin queues every host
  event and the engine dispatches them at their sample, so the shell no longer splits blocks itself.
- **Articulations:** latched state from keyswitches (base key 24 = C1 in C4=60 naming: Normal, Palm Mute,
  Legato, Slide, Dead) or the Articulation parameter. Palm mute amount = max(keyswitch depth, palm CC
  (default CC 4), Palm Mute parameter). Vibrato depth from CC 1 (mod wheel).
- **Legato inference (keyboard):** a note played while exactly one other key is held, at least 40 ms after
  it and within the hammer-on range (default 5 semitones), continues on the same string: hammer-on upward,
  pull-off downward; releasing the upper note pulls back to the held one (trills). Faster overlaps are
  rolled chords and are picked. MIDI guitar mode: a new note on a held string is legato (per string).
  MPE: only with the Legato/Slide articulation.
- **Legato in the engine:** hammer = instant stop change plus a small excitation (35% of velocity) right
  behind the fret; pull-off = instant stop change, no excitation; slide = stop glide, fret by fret on a fretted
  neck (18 ms per fret, 30-250 ms), smooth when fretless.
- **Palm mute:** a scattering junction of a resistive damper at the palm (default 12 mm from the bridge),
  plus a mild loop-loss increase. A stiff damper reflects and shortens the string (it went +65 cents sharp
  and brighter); a weak one mostly absorbs, and because high modes move more near the bridge it darkens
  the tone by itself. Full palm mute: t60 5.9 s -> 0.47 s, highs above 1 kHz down ~34 dB, pitch +1 cent.
- **Vibrato:** control-rate LFO on tension, one-sided (pitch only rises, like pushing the string across the
  fret), on fretted sounding strings. Rate parameter (default 5.5 Hz), depth parameter at full controller.
- **Pickup click fix (affects M1 levels):** a pluck sets the string shape at once; in steady running the
  velocity pickup turned that step into an impulse, about 10 dB above the calibrated level (strums clipped).
  The M1 level tests all started from a fresh engine, whose first block happens to hide it. The pickup now
  re-references a string's taps after every excitation or instant length change; the calibration was right
  for the fixed behaviour. Regression test: `note_level_does_not_depend_on_history`.
- **MIDI rules:** out-of-range notes ignored (default) or folded by octaves; when strings run out, keep the
  newest (steal) or oldest note; pitch wheel bends the last note, all notes, or nothing.
- **Fretboard view** (nice-plug-egui 0.6.0, egui 0.37, OpenGL): drawn from the instrument file at one
  pixels-per-millimetre scale: tapered neck, frets at their true positions, inlays, angled pickups, bridge,
  pick position, palm shading, the hand band and live fingering (filled = held, ring = open or ringing).
  Click a fret to lock the hand there (the Fret Hand Position parameter, saved and automatable); click the
  nut or right-click for automatic fingering. Audio thread to GUI through plain atomics. Body is a plain
  silhouette until the M6 vector bodies. Headless preview for screenshots:
  `cargo run -p wingfret-plugin --example fretboard_preview -- out.ppm 2`.
- **Licence note for release review:** egui's default fonts are OFL-1.1 / Ubuntu Font Licence. Using such
  fonts in a GPL program is generally accepted, but confirm before distribution or switch to a font under a
  GPL-compatible licence.
- **Performance scripts:** `wingfret play script.toml -o out.wav` plays notes, keyswitches, CCs and bends
  through the full engine (`tests/clips/m2-*.toml`).

### M3
- **Bridge:** body modes as positive-real resonators (bilinear bandpass), solved with the strings in
  closed form each sample. String impedance is `T / c`. Defaults: five solid-body modes, peak
  admittance 0.005 of the mean string impedance. A unison open string picks up about -14 dB of a
  played note when idle strings are unmuted, about -28 dB with the default hand muting. The loop
  subtracts the bridge's phase delay at each note's frequency, so pitch stays within 1 cent; only
  exact unisons pull each other (as on a real guitar). The test instrument (`test6.toml`) has a
  rigid bridge so the bank tests measure the waveguide alone.
  - A first version reflected `2 y_b - y_in`; the string end's displacement is the sum of its two
    waves, so the correct reflection is `y_b - y_in`. The error made a free bridge reflect three
    times the wave and the coupling unstable above admittance 0.1. The energy test runs at 0.2,
    the most a file may set.
- **Retake:** picking a sounding string swaps its loop into a tail voice (old filters and tap
  positions), which fades over 8 ms while the string restarts from rest. Swapping buffers costs
  nothing; the cleared line is one memset. High-frequency energy at a retake is within 1 dB of a
  pick on a silent string.
- **Harmonics and pinch harmonics:** a second point damper (like the palm) at a node, held for 70 ms
  (harmonics) or 18 ms (pinch, at the node nearest the thumb). Natural harmonic: fundamental 60 dB
  down.
- **Noises** are filtered noise bursts driven into the string at a point, so the string and pickups
  shape them: pick scrape (-28 to -33 dB of the note), release (-40 dB), squeak on wound strings
  during slides (pulsed, -35 dB), tap thump.
- **Fret buzz** is a one-sided collision with the next fret toward the bridge. A released pluck
  reaches about 0.8 mm there at full velocity, so the default clearance (4.5 times the static
  action there) only buzzes beyond that; the control brings it down to 1.5 times.
- **Humaniser:** each note's variation comes from a hash of the seed and its song position
  (1/960 beat), so it is the same from any start point; notes at one position share a delay
  (chords stay chords). Pick position varies by a hash of string and velocity.
- **Ghost notes:** velocity under the threshold: picked, then released with the normal release mute.
- **State:** `wingfret_state` saved with the project: version, instrument name, the instrument file.
  Version 0 (M1, M2 projects) migrates to Wren. A newer state's unknown fields are ignored.

### M4
- **Strokes** are performance events with a delay: the performer emits each string's pluck with its
  offset, the engine puts delayed events in a fixed queue (512) and renders up to the next one, so a
  strum is sample-accurate across any block size (test: block sizes 4096, 64 and 37 give identical
  output).
- **Voicings** are searched on the instrument itself (any tuning, 4 to 12 strings; the six highest
  strings are voiced): per hand position, every combination of muted / open / fretted chord tones
  within four frets, scored for strings sounding, root in the bass, open strings, stretch, inner
  muted strings and fingers (one barre plus three). Standard tuning gives the textbook open shapes
  (C x32010, G 320003, D xx0232, Am x02210, Em 022000). Each chord and region is searched once and
  cached in a table allocated with the instrument (a few thousand evaluations, well under a block).
- **Pattern clock** is computed from the song position, not counted: a step fires when its beat
  falls inside the range played since the last block. A range that does not continue the last one
  (loop, jump, start) restarts the count, so loops and tempo changes stay on the grid. With the
  transport stopped, a pattern runs from the moment the chord is pressed at the last host tempo.
- **Lookahead** is a fixed 30 ms: notes are queued that much later and the host compensates. Strums
  start half their length early (centred), note-ons within the join window are gathered into one
  chord, and humanising becomes early-or-late.
- Muted strings and chucks: picked, then damped at once with the fretting hand modelled as a
  damper in the middle of the string.

### M5
- **Two plugins, one library:** `Wingfret<E: Entry>` with `Guitars` and `Bass` entries; both exported by
  the same CLAP and VST3 bundles. The guitar entry keeps the M1 IDs; the bass entry is
  `io.github.wingfret.bass` / `WingfretBass0001`. Per entry: instrument list, keyswitch base (Bass 0:
  Vesper's low B is MIDI 23), plucking, pick position, pickup selector, window width.
- **Instrument switching** without allocating on the audio thread: process() asks a builder thread (one
  per plugin instance) for the new engine with an atomic store, takes it from a lock-free queue
  (`crossbeam-queue`, MIT/Apache) and hands the old one back to be dropped there. nice-plug's own task
  queue was tried first: its worker thread is shared by all instances and quits when a task arrives for an
  instance just destroyed, so destroying the next instance aborted (seen once in clap-validator on CI). The project state embeds the selected instrument's file, so a
  saved project keeps playing the instrument it was made with.
- **Multiscale:** data only in the engine (each string has its scale length). The view aligns the strings
  at the neutral fret: slanted nut and bridge, fanned frets, angled pickups and pick position per string.
- **Pitch on every instrument** is within 0.001 cent with the body still. With the moving body, notes that
  land on a body mode are pulled up to 5 cents (wolf notes; E4 on the 330 Hz mode is the worst); the
  test allows that only within a quarter tone of a mode.
- **Slap and pop:** a strike (initial velocity, not displacement: harmonics fall at 6 dB/octave instead of
  12) over the end of the neck, then for 40 ms the string bounces off the frets at the strike point (a
  mirrored, passive contact). A plain clamp only damped the string; a contact for the whole note made hard
  pops lose 10 dB of fundamental. Result: at a similar fundamental, 10 to 18 dB more 1.2 to 3 kHz than a
  finger pluck.
- **Fretless:** fingertip termination adds a little low loss and more high loss (highs 8 dB down after
  0.5 s, fundamental 2 dB). The M0 values (+0.5 / +6 per second) killed the note.
- **Release clicks:** a release mute switched the loss filter at once; its phase delay (up to 999 samples
  at a bass fundamental) moved the read point and clicked, louder than the note on the basses. Damping now
  ramps over 15 ms, counted from the change (so renders are the same however the host splits blocks), and
  the loss pole is capped at 0.9 (phase delay up to about 9 samples).
- **Bass level:** a medium finger note on Tawny or Vesper peaks near -16 to -20 dBFS, like the guitars;
  85 % of the energy is below 250 Hz and nothing below the fundamental (sub content 98 dB down).

### M6
- **Bodies and headstocks** are SVG outlines in millimetres (`crates/wingfret-plugin/assets/`), traced
  from the concepts with `design/tools/trace_concept.py` (threshold, Moore boundary trace,
  Douglas-Peucker, Catmull-Rom curves with handles capped at a third of the chord so sharp feather tips
  cannot loop) and scaled so the body is life-size around the real bridge position. They are
  triangulated once by ear clipping for egui, which only fills convex shapes.
- **Left-handed view** mirrors the finished list of shapes (text is re-anchored), so drawing code has
  one orientation.
- **Piezo:** the bridge force the bank already computes, times the sample rate, through a preamp model
  (highpass, presence peak, top cut). Calibrated to the same DI level as the magnetic bridge pickup.
- **Amp:** drive stages at 4x with 8th-order Butterworth IIR resampling filters, so no latency (a
  linear-phase FIR would have added latency that changes with the amp switch). Aliases from a 1.3 kHz
  tone at full high gain stay 48 dB under the harmonics. Make-up gain keeps the level steady over the
  gain range; per-voicing output trims put a driven sound near the DI's loudness.
- **Cabinets:** uniform-partitioned convolution (64-sample partitions) with the first partition done
  directly, so no latency. Built-in cabinets are synthesised filter responses (no third-party IRs).
  Every IR is normalised to 0 dB average gain over 150 Hz to 3 kHz: unit-energy normalisation made
  cabinets about 10 dB louder than the DI (their energy is all in the passband) and clipped.
- **User IRs** load on the builder thread (WAV via `hound`), are resampled with a windowed sinc,
  cleaned of non-finite values, cut to 0.5 s and handed to the audio thread like engines. The path is
  saved with the project; activation loads it at once so an offline render starts with it.
- **Presets** are TOML files with typed values (unknown keys and enum ids are rejected, numbers are
  checked against the parameter ranges in tests), applied through the host's parameter setter so
  every change is recorded. Parameters a preset leaves out go back to their defaults. The plugin does
  not store which preset was chosen; the parameters are the state.
- **Name check:** a checklist in `docs/name-check.md`, left for the owner (searching the names
  publicly would announce the project before release).
- **CPU** (Wren, 48 kHz): engine 1.2 %; with high-gain amp and a built-in cabinet 2.0 %; with a 0.5 s
  stereo user IR 3.2 % of one core.

### M7
- **Modal bank** (`wingfret-core::modal`) behind the same `StringBank`; `Banks` dispatches to the
  chosen one. Control state goes to both banks, so switching is instant and allocation-free; what is
  ringing stops. Chosen with the "String Model" parameter, `string_model` in scripts, or
  `--model modal` on `play`, `render-all` and `bench`.
- **A/B on an ideal string** (no stiffness, rigid bridge): both models agree within 0.1 dB in level,
  decay over 2 s and brightness on every tested note of Wren and Tawny. This validates the pluck
  projection, tap shapes and decay mapping, and is kept as a test.
- **A/B on the real instruments:** pitch is exact in both models (partial 1 within ±0.01 cent in the
  modal bank). Level within 3 dB, decay within 7 dB (notes near a bridge resonance decay faster in the
  waveguide, whose bridge moves). The waveguide is brighter: by 2 to 6 dB on guitars and 9 to 15 dB on
  basses. Without stiffness the difference vanishes, so it comes from the waveguide's stiffness
  filter. It is an allpass chain at the bridge with a delay budget; a pluck shape written into the
  loop does not account for it, which inflates the upper partials. The modal bank keeps the ideal
  pluck spectrum. The owner listened to both in Spinus and found both usable, each with its own
  character, so the brighter waveguide stays as it is (see the owner decisions). A dispersion-aware
  waveguide excitation stays an option for later, not a fix that is needed.
- **CPU** (48 kHz, strummed chords): Wren 5.0 % of one core (waveguide 1.2 %), Vesper 3.0 %
  (waveguide 1.2 %). Silent strings are skipped (no bridge coupling to keep them going).
- Both models ship; the waveguide stays the default.

### Piezo level (found testing in Spinus)
- The bridge force summed the strings' slopes without weighting them, so a heavy wound string
  pushed the bridge no harder than a plain one. Chords on low strings lost piezo level (Noctule's
  strummed chords: 7 LU quieter with the piezo up), and the level had been calibrated on note
  peaks of the Wren only, while a piezo's peaks are sharper than its loudness.
- Now each string's force is weighted by its wave impedance (tension over wave speed) relative to
  the instrument's mean, in both string models. The common gain matches the Wren's piezo to its
  magnetic pickups in loudness, and each instrument has `piezo_trim_db` under `[bridge]`.
- A test holds every instrument's piezo within 2 dB of its magnetic level on single notes, open
  strums and strummed chords, and keeps hard piezo strums 3 dB under the limiter.
- Piezo Mix is an equal-power blend: the two signals are mostly uncorrelated, so a straight
  crossfade dipped 2 to 3 dB around the middle of the knob (measured in Spinus).

### Build: glibc floor
- Spinus runs as a Flatpak (runtime org.freedesktop.Platform 25.08, glibc 2.42) and could not load bundles
  built on the development machine (glibc 2.43): `atan2f@GLIBC_2.43` from egui's math crate, plus
  `pidfd_*@GLIBC_2.39` from the Rust standard library. Not fixable in our code.
- Release bundles are built in CI on Ubuntu 22.04 and checked with `scripts/check-glibc.sh` against a
  floor of glibc 2.35. Local builds are for development only.
