# Wingfret Guitars: roadmap

What is still to do, most useful first within each part. `docs/implementation-plan.md` records how the
milestones were built. Last updated 2026-12-26 with the owner's acceptance criteria,
version 0.1.0, no release tag.

## MIDI controllers · 2027-01-01

Guitars and Bass map the MIDI wheel centre exactly to zero. CC 121 lifts the shared
sustain pedal and clears palm and vibrato controller overrides. It centres the
keyboard wheel or the addressed guitar or MPE channel, preserving per-note tuning,
held keys and panel settings.

## Editor fixes · 2027-01-01

Electric instruments now show individual wood finishes, edge binding, tuners,
pickup poles and bridge saddles. Previous and next buttons step through the
family, and the tuning and preset menus have separate labels.

The factory menu follows the selected instrument and derives its label from the sound
parameters, including after recall. The Sound tab follows the magnetic pickup layout.
The label treats all three centre positions as Both on dual-pickup models and ignores
controls for absent pickups and unavailable coil splits.
Host parameter IDs and selector values stay unchanged. The tuning row now explains
how to edit a string.

## 0. Acceptance criteria

Set out by the owner on 2026-12-26 and confirmed to the team the same day. Every part below
serves these.

The instruments are accepted when they are suitable for grand symphonies and for metal.

1. **Recreate in Spinus some famous orchestral symphonies:** a large offline render, with
   tens of instruments and up to almost a hundred, and a long render time acceptable. About
   five classic symphonies, not all necessarily in one, chosen to show as many instruments as
   possible; which ones is the team's choice.
2. **Symphonic metal parts as well,** since orchestras rarely use electric guitars, bass and
   drums: coverage for those beside the symphonies.

A Spinus project needs Spinus to open, so the projects stay local. Renders may be kept in the
repository to show what the instruments can do; that is optional.

Still open for the coordinator:

- what a recreation has to match to count as one;
- which instrument families this brings forward, and when: the orchestral families are proposals
  today, and the owner expects the goal to be some weeks off;
- for planning, the number of loaded instances apart from the peak of simultaneously active
  voices, and, for a fixed workload, the render duration, the peak memory and repeatability.

## 1. Where the sound stands

Use direct recordings with effects bypassed. Keep plugin names, capture settings and
recordings outside the repository. Identify the reference for each comparison by its
Wingfret instrument.

| Wingfret | Reference setup |
|---|---|
| Swift | Three single coils, bridge and neck takes |
| Linnet | Two single coils, bridge and neck takes |
| Rook | Two humbuckers, bridge and neck takes |
| Wren | Bridge and neck takes. The reference has a neck humbucker and Wren has a single coil. |
| Kestrel | Active bridge humbucker |
| Noctule | Nine strings, bridge pickup |
| Tawny | Four strings, separate neck and bridge single coils |
| Vesper | Five strings, pick and bridge pickup |
| Serotine | Four strings, one split-coil pickup |

### Four-string bass sustain, 2026-12-16

Reused the archived fingerstyle DI recordings. The pickup selection on the dual-pickup reference is unconfirmed,
so the comparison covers Tawny's combined sound. The earlier Tawny pass used the split-coil reference.
Both basses now have individual string decay times and weaker coupling at 260 Hz to
prevent middle C dying early. Serotine's split-coil resonance moved from 1.75 to 2.25 kHz.

Mean absolute error in RMS level drop over 14 notes, in dB. Lower is closer to the reference.

| Instrument | Waveguide before → after | Modal before → after |
|---|---|---|
| Tawny vs the dual-pickup reference | 5.26 → 2.46 | 4.40 → 2.36 |
| Serotine vs the split-coil reference | 5.58 → 2.16 | 4.73 → 1.94 |

To repeat with Python 3 and FFmpeg, supply local WAVs with effects bypassed. Use sounding
MIDI keys 28, 33, 38, 43, 35, 40, 45, 50, 55, 60 at velocity 0.8, then 28, 33, 38, 43 at
0.5. The captured plugins took MIDI one octave higher. Start at zero, hold for three seconds
and leave one second between notes. The script compares the left channel at 48 kHz from
50–350 ms and 1.5–2.5 s after onset. Pass `--instruments DIR` to test older definitions.

```sh
cargo build --release -p wingfret-cli
python3 scripts/compare-basses.py --tawny /path/to/tawny.wav --serotine /path/to/serotine.wav
```

The original [listening clips](../tests/renders/basses/) contain only Wingfret Waveguide output
at unchanged gain, playing E1, middle C and soft G2.

### Capturing the reference basses in Spinus

The comparison script can generate a Spinus command file for both installed Windows plugins.
The examples use a native Spinus command. For Flatpak, use the same arguments with
`flatpak run --user --filesystem="$work" io.github.tuturu742.spinus` and a directory visible to the app.
Keep the command file, projects and recordings outside Git. The file embeds local plugin paths.
Store the local plugin records in `~/.config/wingfret/bass-references.json` or
pass `--references FILE`. Use the exact names reported by the host. Each record gives
a bundle filename relative to the plugin directory and optional preset and parameter
settings. Verify the bypass settings after changing plugin versions. For example,

```json
{
  "tawny": {"name": "Local dual pickup", "manufacturer": "Local", "bundle": "dual.vst3", "values": {"21": 1.0}},
  "serotine": {"name": "Local split coil", "manufacturer": "Local", "bundle": "split.vst3", "preset": "Dry"},
  "vesper": {"name": "Local five string", "manufacturer": "Local", "bundle": "five.vst3", "text": {"Capo": "0"}}
}
```

```sh
work=$(mktemp -d)
plugins="$HOME/.local/share/Spinus DAW/windows/bridged/vst3"
python3 scripts/compare-basses.py --sweep --spinus "$plugins" > "$work/notes.json"
spinus --run "$work/notes.json" --save "$work/basses"
spinus --render "$work/basses" --out "$work/mix.wav" --stems "$work/stems" --tail 2
python3 scripts/compare-basses.py --sweep \
  --tawny "$work/stems/01 Tawny reference.wav" --serotine "$work/stems/02 Serotine reference.wav"
```

Omit `--sweep` from both commands for the 14-note comparison. The sweep plays A2 through
G3 chromatically three times at velocities 0.8, 0.5 and 0.8 without resetting the plugins.
Two separate Spinus renders reproduced the same pattern. D3 dropped 15.1 then 5.5 dB
on the dual-pickup reference and 19.5 then 6.3 dB on the split-coil reference across the two 0.8 passes. Both Wingfret
Waveguide results fall between these extremes. Check string choice and note history
before fitting a fixed resonance to D3.

For a wider check, replace `--sweep` in both commands with one of these options.
Start a fresh Spinus project for each option.

- `--neck` plays all 33 semitones from C4 down to E1 at velocity 0.8, then back up at 0.65.
- `--order` swaps those velocities and adds the same 33 notes in a fixed shuffled order at 0.8.

On both descending runs the split-coil reference lost 8.0 and 8.9 dB on D♯3 and E3. On both ascending
runs it lost 22.3 and 24.5 dB. The shuffled pass lost 20.3 and 23.7 dB. The difference
persisted after swapping velocities. The captures do not identify which string was used.

### Serotine Waveguide follow-up

Body modes at 160 and 322 Hz shorten D♯3 and E3 without reproducing the largest
losses in the split-coil reference on every pass. The [before](../tests/renders/basses/serotine-neck-before.wav)
and [after](../tests/renders/basses/serotine-neck-after.wav) clips play D3, D♯3, E3 and F3
from the first sweep at the same gain. The middle two notes drop 12.7 and 13.3 dB,
up from 9.0 and 8.9 dB. Modal uses a rigid bridge and is unchanged.

| Split-coil comparison | Mean absolute fade error before → after (dB) |
|---|---|
| Original 14 notes | 2.16 → 2.22 |
| Three A2–G3 sweeps | 4.45 → 3.87 |
| C4–E1 and back | 2.34 → 2.14 |
| Shuffled E1–C4 | 2.71 → 2.27 |

### Tawny follow-up against the dual-pickup reference

The G string sustains longer in both models. In Waveguide a narrow 49 Hz mode shortens
G1 while preserving the thumb slap on A1. The 155 Hz mode brings D♯3 closer to the
ascending reference. The two pickup resonances moved to 1.5 and 2.5 kHz based on the
combined fingerstyle sound and the slap and pop check. Individual pickup settings in
the reference are still unknown.

| Dual-pickup comparison | Waveguide fade error (dB) | Modal fade error (dB) |
|---|---|---|
| Original 14 notes | 2.46 → 1.70 | 2.36 → 1.82 |
| Three A2–G3 sweeps | 3.71 → 2.93 | 3.38 → 2.81 |
| C4 down to E1 | 2.71 → 1.79 | 2.43 → 1.67 |
| E1 up to C4 | 2.72 → 1.99 | 2.73 → 2.32 |
| Shuffled E1–C4 | 2.83 → 2.14 | 2.66 → 2.29 |

Compare [before](../tests/renders/basses/tawny-neck-before.wav) and
[after](../tests/renders/basses/tawny-neck-after.wav) at unchanged gain. Both clips play
G1, G2, D♯3 and G3 through Waveguide at velocity 0.8. G1 still fades by only 10.2 dB
against 14.6–15.1 dB on the dual-pickup reference. A stronger resonance pulled pitches over one cent
or reduced the contrast between a slap and a finger pluck.

### Vesper against the five-string reference

The five-string comparison uses a pick and the bridge humbucker. Shorter decay on the
low B and E strings and longer decay on the upper strings bring their sustain closer
together. The bridge pickup resonance moved from 2.3 to 2.05 kHz. Weaker coupling at
260 Hz keeps middle C from dying early in Waveguide.

| Five-string comparison | Waveguide fade error (dB) | Modal fade error (dB) |
|---|---|---|
| Original 14 notes | 3.76 → 1.50 | 3.09 → 1.55 |
| Descending, ascending and shuffled B0–C4 (114 notes) | 4.30 → 2.19 | 4.08 → 2.09 |

The [before](../tests/renders/basses/vesper-neck-before.wav) and
[after](../tests/renders/basses/vesper-neck-after.wav) clips play B0, E1, G2 and C4
through Waveguide at velocity 0.8 with identical gain. Repeat the wider comparison
with the same Spinus setup as above in a new directory.

```sh
work=$(mktemp -d)
python3 scripts/compare-basses.py --spinus "$plugins" --vesper --order > "$work/notes.json"
spinus --run "$work/notes.json" --save "$work/vesper"
spinus --render "$work/vesper" --out "$work/mix.wav" --stems "$work/stems" --tail 2
python3 scripts/compare-basses.py --order --vesper-reference "$work/stems/01 Vesper reference.wav"
```

Omit `--order` from both Python commands for the original 14 notes, which start at E1.

### Noctule against the nine-string reference

All nine instruments now have per-string sustain fits. Noctule’s three lowest strings
fade faster and the upper strings ring longer. Reducing bridge admittance from 0.005
to 0.003 kept the worst measured fundamental error under 0.90 cents across 225 positions
with the moving bridge, using the pitch test in `instruments.rs` at every fret from 0 to 24.
The [before](../tests/renders/noctule/sustain-before.wav) and
[after](../tests/renders/noctule/sustain-after.wav) clips play C♯1, B1, G3 and E4
through Waveguide at velocity 0.8 with identical gain.

| Nine-string comparison | Waveguide fade error (dB) | Modal fade error (dB) |
|---|---|---|
| Original 22 notes | 3.35 → 1.88 | 3.08 → 1.60 |
| Ascending and shuffled C♯1–E5 (104 notes) | 4.58 → 2.23 | 4.34 → 2.37 |

Use the same note lengths, spacing and RMS windows as the bass comparison. Set the
reference to the DI preset with capo zero. Send the actual pitches without transposition.
Use a pick at 90 mm and the bridge pickup in Wingfret. For the original sequence play MIDI
25, 30, 35, 40, 45, 50, 55, 59, 64, 32, 37, 42, 47, 52, 57, 62 and 69 at velocity 0.8,
then the first five at 0.5. For the wider check play keys 25–76 at 0.65, then shuffle
the ascending list with Python’s `random.Random(45).shuffle(keys)` and play it at 0.8.

### Earlier measurements

The following measurements were taken on 2026-12-12 through the installed plugin.

| Property | Reference | Wingfret |
|---|---|---|
| Attack band balance, 160 Hz to 2.5 kHz | | within about 1 to 3 dB on the six-string guitars |
| Pitch settling after the pluck | 2 to 12 cents | 2 to 8 cents (Wren bridge 8.3 against 12.0) |
| Wobble of a partial's decay | 0.5 to 1.9 dB | 0.9 to 1.1 dB |
| Above 3 kHz in the first 15 ms, over the note's body | +3.7 to +10.9 dB | +7 to +11 dB |
| Fade over 2.5 s, error per note | | 1.7 to 3.0 dB on the four refitted guitars |
| Highs of low wound notes, error | | 2.7 to 3.5 dB on the four refitted guitars |

CPU at 48 kHz for a six-string strum on the Wren: Waveguide about 3 % of one core, Modal about 9 %
(1.6 % and 5 % with String Beating at 0 %).

## 2. Sound: open differences from the references

1. **1.5 to 2 kHz is 6 to 8 dB too strong on low notes of the Wren and Rook.** Not yet understood; look
   at the pickup resonance and the pick position together before changing either.
2. **The tail is dark at 2.5 to 5 kHz** on Wren, Swift and Rook (4 to 6 dB under the references from
   1.5 to 2.5 s). It is the price of the shorter wound-string highs in #55; the decay curve needs a
   shape with a middle step, not two values and a corner.
3. **The Waveguide's tail above 5 kHz is 12 to 36 dB under the references** on the six-string guitars
   (the Modal one is mostly within 3 dB). The loss filter's top is too steep.
4. **Check string choice around D♯3 and E3.** The new Serotine modes improve the
   ascending sweep but shorten those two notes too much on descent. Confirm fingerings
   before changing the modes further. On the ascending sweep the dual-pickup reference drops 13–14 dB on
   D♯3 against about 11 dB on Tawny Waveguide.
   D3 itself varies with the pass (§1).
   Revisit Tawny's strong 640–1250 Hz band and Serotine's soft attacks. Vesper still has
   excess energy at 2.5–5 kHz in the tail, particularly in Modal.
5. **Fretted low notes on Noctule often ring longer than the reference.** Check
   string choice and fret losses around F♯1 before increasing open-string damping.
   Check the wound-string highs (#55) separately on Noctule and the basses.
   The Noctule's attack at 2.5 to 5 kHz reads +8 to +10 dB as a median
   over notes (−2 dB as a power mean), so some notes are far off.
6. **Kestrel's tail is 10 dB too strong from 1.2 kHz up;** it has its own sustain per string but not
   the wound-string highs fit.
7. **Pick snap overshoots on Linnet neck and Rook bridge** (3 to 4 dB over the reference above 3 kHz
   in the first 15 ms). Make the snap gain a per-instrument or per-pickup value.
8. **Pitch glide undershoots on the Wren** (8 cents against 12 to 16 at velocity 0.8). Measure the
   reference at several velocities before raising `pluck_glide_cents`.
9. **Linnet neck is 3 to 5 dB dark above 1.25 kHz; Swift neck 2 to 4 dB dark.**
10. **Wren neck is 5 to 7 dB bright above 2.5 kHz.** By design (single coil against a humbucker).
    Only act if a single-coil-neck reference is added.
11. **Brightness changes too little with velocity:** 0.5 to 1.0 semitones of spectral centroid from
    soft to hard, against 0 to 4.6 on the references.
12. **Dead spots are not modelled.** The references' notes differ in sustain from fret to fret; ours
    follow a smooth curve. Needs the neck's resonances at the nut end.
13. **Attack crest factor is 1 to 4 dB under the references.**
14. **Slap bass lacks the 25 ms thump and clank** (in a song it is 14 to 23 dB darker than the
    reference above 2.5 kHz). Needs a lossy fret contact; shortening contact times is not the fix.
15. **Waveguide hammer-ons are brighter than Modal ones** (the read point moves at the bridge).
16. **Waveguide attack burst on stiff strings** (the dispersion filter and empty loop filters at the
    pluck), found before 0.1.0. Measure again: #36 moved the dispersion filter and may have changed it.
17. **Recheck picked Tawny against the dual-pickup reference.** The earlier bridge pickup comparison in a metal
    mix showed about 10 dB excess above 1.6 kHz. Verify that difference with matching playing
    technique and pickup settings after the fingerstyle adjustment.

## 3. Engine and performance

1. **String Beating doubles the string cost.** Run the second plane at a lower partial count, or only
   for strings that are ringing above a level, to win most of it back.
2. **Pick snap is a shelf on the string output,** not part of the pluck. A pluck model that puts the
   energy into the string would also brighten the sympathetic strings and the piezo correctly.
3. **Dispersion-aware waveguide excitation** (the Waveguide is 2 to 6 dB brighter than Modal on
   guitars, 9 to 15 dB on basses; the owner accepted this as each model's character, so optional).
4. **Compare the DI level with amp capture input levels** (open since M1).
5. **Waveguide slap/pop polarity and plane-2 contact width:** `WaveguideBank` strikes currently
   displace away from the frets on sample 0 (opposite polarity to `ModalBank`, delaying initial
   fret impact by half a period), and `Banks` scales plane 2's excitation velocity rather than its
   output gain (widening plane 2's contact time and attenuating single-plane excitations by up to
   1.2 dB). Measure and re-check slap/level calibration before changing either.
6. **Recursive-filter denormal flushing and slow-parameter smoothing** in `wingfret-core` /
   `wingfret-perform` (`architecture.md` §8.8, §10), plus `design_dispersion` Nyquist guard on
   extreme high-stiffness / high-fret strings.
7. **Remaining `architecture.md` playing features:** Whammy control, tremolo picking, MIDI learn,
   MPE/CLAP per-note pressure & CC74/brightness, oldest-ringing string stealing (`StringState.age`
   is tracked but unused), and keyboard pre-bends / `WheelMode::LastNote` bend cleanup.
   The plugin also lacks editable patterns (§9.6) and a distinct tapped harmonic (§6).

## 4. Plugin and presets

All 41 factory presets restored their exported parameters in Spinus in both CLAP and VST3
(82 saved projects, 2026-12-16). Use a Spinus build with the VST3 preset fix. Earlier builds
could report success while leaving the default instrument selected.

1. **Review preset loudness with representative performances.** In Spinus, a four-note
   CLAP check (MIDI 40, 45, 50 and 55 at velocity 0.8) measured −31.6 to −19.7 LUFS for
   guitars and −21.4 to −15.7 LUFS for basses. The highest true peak was −7.1 dBTP.
   Compare clean and driven presets on chords and bass lines before adjusting gain.
2. **Slide is easy to miss:** it is a keyswitch (base + 3). Consider showing the keyswitches on the
   editor's keyboard strip.
3. **Check cabinet bypass during live playback.** In an isolated Spinus 0.1.0 session with
   audio stopped, instrument and preset changes refreshed the fretboard, invalid embedded
   fret counts showed a warning and loading a missing IR after a valid one showed an error.
   Check the audible switch to bypass with a running audio device.

**Tuning presets and per-string semitones**, approved by the owner on 2026-12-22. The data
layer is in `wingfret-instrument`: a preset table for six, seven, four-string and five-string
instruments, and a transform that moves each string's open pitch by its semitones, its tension
following the square of the ratio and its inharmonicity going against it, so the fingering, the
strings' pitch and the display agree by construction. Through the real engine every open string
of every preset is within 0.214 cents of its intended note. What falls outside an instrument's
bounds is refused and named, never clamped. On a seven-string the rows that keep the low B say
so in their names.
The saved state is at version 2: it names a tuning preset and carries whole semitones per
string beside it, the instrument is stored as loaded, and the one played is built from it under
the tuning. A version-1 session recalls as Standard with no offsets; the registry's state version
for the guitars and the bass is 2. The engine and the editor take the instrument to play from
one read-only resolution of the saved state, so under a recalled tuning the fretboard shown is
the one played, with the file's and the tuning's warnings beside it.
The editor has a Tuning menu beside Instrument and a semitone control for each string. A change
is a counted write of the saved state, the write a host makes on a project load, so the builder
thread builds the engine again and the fretboard follows; nothing new runs on the audio thread.
A preset that the kept per-string semitones would make unplayable is refused whole, the counter
unmoved. Walking the selector away and back ends in Standard; loading the project again restores
its tuning. A line under the controls names a tuning that drops a string among the keyswitches,
when the base is above 0; nothing is remapped.

## 5. Demos and listening material

1. **Re-render the eight genre demos** with the build after #55 and re-balance them; the delivered
   ones are from #48.
2. **Re-render the reference versions of the demos** if the comparison is still wanted.
3. **Owner listening pass** on the A/B set of 2026-12-12 (each note four times: reference, before,
   Waveguide, Modal) to rank section 2 by ear, not by number.

## 6. Release

1. Name and trademark check (`docs/name-check.md`), left for the owner.
2. Version stays 0.1.0 and untagged until the owner calls the sound ready.
3. Builds are Linux x86_64 only; Windows and macOS are not started.
4. An acoustic guitar is planned as a separate plugin, not part of this one.

## Shared offline measurements

A0a moved the CLI analysis functions to `wingfret-measure`. The original
`wingfret_cli::analysis` API keeps Blackman-Harris windowing. Acoustic tests can
select a symmetric Hann window with `Spectrum::with_window`. Peak searches check
the interpolated frequency against the requested bounds, even for bands narrower
than one FFT bin. Shared partial decay measurements with fit quality
remain open.

The electric fixtures in `fixtures/electric/a0a` now have a
[stable timing baseline](callback-cost.md#electric-reference-run) for Wren,
Noctule and Vesper at 48 and 96 kHz, including the first callback.
The engine prepares open-string dispersion fits for both vibration planes
during construction and warms long cascades in parallel at each pluck.
Before extracting shared DSP, compare on the same core at comparable frequencies.
Lower clock speeds and first plucks after retuning or adding a capo still need
separate measurements.

## Plugin identities

A0c adds a data-only registry for the existing electric bundle and reserves
provisional acoustic identities. Workspace tests check the electric classes,
state versions, preset namespaces and bundler coverage. The electric plugin
uses the registry only in tests. Linux CI cross-checks the acoustic definition,
model, core and performance libraries for Windows x86-64 and macOS ARM64.
The model tests render at 44.1, 48, 88.2, 96, 176.4 and 192 kHz,
and through the engine the same open note keeps its pitch, level and fall at
every one of them: within 0.002 cents, 0.02 dB and 0.012 dB of the 48 kHz
render on 21 notes of the seven models, unison courses apart. Linux CI checks
that both electric plugin files are present and nonempty. For each registered
class it compares CLAP and VST3 preset names and state bytes, then checks the
VST3 preset class ID against the registry. The exporter's read-only `--check`
compares each class directory with the factory catalogue, catching missing,
extra or outdated presets even when both formats agree. The registry check rejects
unexpected formats, vendors and classes in an isolated package staging directory,
anything else at its top level, and symbolic links wherever they stand, in place of
the stage directory itself included: a release archive keeps a link and not its
target. Shared installation directories can contain other packages. Multi-bundle
packaging checks and native host tests remain open.

## Acoustic development

A host reset returns idle acoustic strings to their open stops and clears bends
and note damping. A regression test compares the next 10,240 samples of coupled
bridge output with a fresh bank at the same tuning and palm settings.

The acoustic bank smooths the reported saddle force of a fresh pluck over
1.25 ms. The correction sums to zero and stays outside the string feedback
loop. Rapid retakes have bounded correction storage. Tests cover overlapping
attacks, fault recovery and block boundaries.

Acoustic plucks now account for filter delays when placing the pick. Rigid-bridge
tests check harmonic suppression at three positions on open and fretted strings.
Harmonic touch and palm damping use the same physical length and interpolate
both travelling waves. Tests check that touching a node preserves the selected
partial while damping the fundamental. Check the mapping again when changing
the contact model.

The sleep regression compares re-excitation across the last quiet frame and
the first sleeping frame at five rates from 44.1 to 192 kHz. It measures the
first period, the largest sample difference and the half-second RMS error
relative to peak saddle force. Repeated attacks from sleep must match exactly.

The `wingfret-acoustic-def` crate defines the headless rendering interfaces, event
timing, controls and validation for the separate acoustic instruments. Course
stops must fall within absolute frets 0–36.

Each family can now use the plugin framework in its own adapter. The existing
electric guitar and bass bundle keeps its identities and saved state.

The acoustic adapter library `wingfret-acoustic-plugin` pins stereo Main with stereo Mic and mono Piezo,
then stereo alone and mono alone. Framework layout descriptors round-trip through
initialization lookup with explicit bus names and channel counts. The adapter binds
host channels without copying. A steel six-string render exercises all three layouts.
The framework buffer adapter preserves the Piezo slot when Mic is disconnected.
Unexpected ports are silenced while timed events still reach the engine.
Bufferless event flushes are supported. On
malformed output layouts the adapter clears only the active frames and advances
the full block through a preallocated discard buffer, preserving timed releases
and automation. Framework exports, the editor, host recall and
packaging the acoustic bundle remain open.

`wingfret-acoustic-models` holds the four launch models as data, with no body yet: steel
six-string, steel twelve-string, nylon six-string and ukulele. The steel loss carries the
starting values of a fit made on a provisional body; nylon and ukulele loss and stiffness are
starting values read from the training renders of their references. Measuring the first partial
through the bank on these models as a test of the repository waits for the shared estimator.

Definitions now validate a per-model velocity exponent, and the performance engine applies
it once at the strike: strength is velocity to that power, full velocity stays full strength.
The three guitars start at 1.44, 1.38 and 1.62, each its reference's rise in loudness from pp
to ff over the linear rise. The four ukulele configurations use 1.0, a linear response, until
velocity is mapped to brightness.
Definitions also validate independent slopes for pick hardness and contact duration.
The engine and bank share the same 0.1 to 10 ms contact limits and use 1 ms for nonfinite input.
All models start with zero slopes, so nothing sounds different yet. The engine applies both
to the velocity as played: the hardness slope to picked notes and picked harmonics, the
contact slope to those and to finger, thumb and nail; taps, hammers and dead notes keep their
strike. Between MIDI velocities 40 and 110, measured through the bank relative to the
fundamental, the steepest contact slope lifts a picked note by about 6 dB at 1.5 to 4.5 kHz
and 10 dB at 4.5 to 9 kHz on the guitars and 4 to 5 and 9 dB on the ukuleles; a finger gets
about 5 and 8 dB on the guitars and 4 and 6.5 dB on the ukuleles, a thumb about half of that.
A hardness slope of 0.3 adds about 1.5 and 2 dB to a pick. The ukulele training figures (8.5
and 12 to 15 dB) are therefore reached by a pick only near the top of both ranges and not by
a finger at all: that gap is open for the fit. Next, fit both slopes alongside the exponent
using training notes. Check dynamics independently on held-out notes after freezing the model.

The engine sends the palm mute amount to every string during ramps and after a reset.
The bank adjusts loop loss and applies a light point damper.
At 48 kHz, velocity 0.8 and piezo mix 0.5, increasing palm mute from 0 to 0.5
reduced mono RMS by 17.34 to 20.94 dB across 34 open courses in the seven rigid models
(200 to 250 ms after the strike). The spread fell from 51.17 to 3.60 dB.

The acoustic control contract now includes a continuous `variation` amount.
It defaults to zero and all five A8 comparison fixtures explicitly disable it.

A note with the harmonic gesture names the pitch that sounds. The engine looks for a course
whose unfretted pitch lies 12, 19, 24 or 28 semitones below it, takes the lowest partial that
can sound it, touches the string at one over that partial and strikes it no further out than
the partial's first antinode. A key no open string can sound is silent and counted, never
played as an ordinary note. Through the bank the harmonic is the string's own partial to
within 0.05 cents on every string of the seven models, with the fundamental at least 35 dB
below the harmonic in the 0.15 to 0.90 s piezo measurement window. On an ideal string,
partials 3 and 5 sit 2 cents above and 14 cents below their keys respectively.
Stiffness sharpens every partial further, by up to
13 cents for partial 5 of the concert ukulele's third string. Whether those stiffness values
are right is for the fit to say. On an octave pair both strings are touched, so the course
sounds the harmonic and its octave. Fretted harmonics are not supported.

The solver measures the hand's reach along the neck, 100 mm, where it used to count three
frets. Frets narrow up the neck and with a shorter scale, so the same hand covers three frets
above the first on a long scale, four from the seventh, six from the twelfth, and five in
first position on a concert ukulele. A span wider than the hand is the first thing avoided
among fingerings; within the hand, the span in frets still prefers the compact shape. Two
kinds of placement change. A chord wider than the hand may take another shape of the same
span in frets that lies closer together: F sharp 2, D3 and D sharp 3 went to frets 2, 5 and
1, 126 mm apart, and now go to fret 2, the open D string and fret 6, 119 mm apart. And with
the hand remembered at the sixth fret or above, a note one fret under the hand that used to
move the hand down is now taken higher on the string below, inside the hand. A single note
low on a long neck is placed as before. Whether the higher stop is the better choice for
tone is for listening.

The engine gives an editor a display snapshot on request: a fixed-size value of 800 bytes
with, for each course, whether it is idle, held, ringing or damped, the fret, gesture and
stroke of its latest attack, each string's sounding pitch, latest strike and level, and a
partner still to come; and beside them the latest knock and triggered stroke and the
counters of what could not be played. Taking one reads state only. Publishing it to the
editor's thread is the adapter's work.

The `variation` control, off by default, gives each strike small seeded differences: up to
1.5 dB of strength either way, 2 mm of pluck position on plucked gestures and 0.08 of pick
stiffness at full amount. Timing is never varied. The values are a function of the seed, the
count of course attacks since the reset or the last transport jump, and the string, so a
knock, a refused note or the host's block size cannot change them; an inserted note does move
the later ones on by one. A jump restarts the count from the song position, so a passage
sounds the same each time it is reached. The two strings of a pair share strength and
stiffness. Through the bank at full amount the fundamental of a repeated open note moves by
at most 2.4 dB and no partial within 30 dB of the strongest by more than 4.6 dB. The position
range is small because of the twelve-string's unison B course: its default pair delay is
177.8 degrees of the fundamental, next to cancellation, and with each string struck at its
own place the fundamental moved by 8.0 dB at 8 mm and 4.1 dB at 4 mm. A wider range, perhaps
with one position for both strings of a pair, is a listening question. The amounts are starting values for the ear,
and the shipped default amount is a preset decision.

String taps and body knocks are checked through the bank. A tap or a hammer-on sounds the
fretted pitch within a cent, on single strings and on both strings of a pair. Against a pick
at the same velocity a tap on a steel six-string is 11 to 15 dB quieter, 2.2 to 2.8 times as
bright by power centroid and slower to arrive. On the twelve-string's octave pairs a tap is
13 dB under a pick, and the octave string stands about 7 dB higher against the low string
than with a pick; whether that balance is wanted is for listening.

The acoustic CLI accepts `body_knock` in JSONL performances for both bank dumps and audio
renders. For example, `{"t":128,"event":"body_knock","strength":0.7,"brightness":0.4}`
triggers a knock at sample 128. Both values range from 0 to 1. Omitting brightness uses 0.48.

A knock strikes no string. On the launch definitions, which have no body modes yet, it is its
noise burst alone and absent from the piezo: at full strength and brightness the burst is
40 dB down in 70 ms, and at strength 0.8 and brightness 0.5 in 105 ms. The same test takes a
definition through the body checks by itself once the fit gives it modes. On a steel
six-string with a six-mode test body a knock at full strength peaks at 0.13 on the mic path,
18 dB under full scale. With the strings damped it falls 40 dB in 285 ms; with them free they
ring on in sympathy, 36 dB under a string picked at the same strength, which matches the
strength of the two and not their physics. Brightness raises the magnitude centroid (1871,
2711, 2824 Hz at 0, 0.5 and 1) but not the power centroid (620, 775, 434 Hz): the burst gets
shorter as it gets brighter while the thump stays, so whether full brightness sounds brighter
is for listening. The knock's impulse is scaled by the strings' total impedance, which is a
level convention and not physics. The test body is a guitar's; a light body is covered by
the bank's own knock test.

The knock's filtered noise used to lose about 3 dB of energy each time the sample rate
doubled. Scaling the noise amplitude by the square root of the rate relative to 48 kHz
keeps the original 48 kHz sound and leaves the bridge impulse alone. A regression test
checks mean burst energy over 32 seeds at three brightness settings, within 0.5 dB of
48 kHz at 44.1, 96 and 192 kHz.

The acoustic command-line tool renders audio as well as bank calls:
`wingfret-acoustic --render <performance.jsonl> --out <file.wav> [--model NAME]` plays a
performance through the engine with the real string bank and transducers on a launch model
and writes a stereo float WAV file. It refuses a performance whose courses are not the
model's, or whose output would be the performance file. The file is one frame longer than
the stated duration, which a measurement over that duration leaves out. Until the launch models have body modes the mic path is silent, so a performance
must set `piezo_mix` above zero to be heard; the tool warns when a render is silent.
`--body <file.json>` puts a body from a local file on the named model for that render: one to
six modes and, if given, the high-frequency radiation gain and corner and the piezo trim. It
is for hearing a candidate body before it is in the repository. A file with a missing or
misspelt field, or a value that is not a finite number inside the stated limits, is refused
before anything is written; nothing is clamped, so a render is of the body in the file.

Radiation between body modes (`wingfret-acoustic-core`): a body of a few modes radiates
almost nothing between like-signed neighbours. `AcousticTransducers` adds one band-pass
radiation filter at the midpoint of each neighbouring pair from 200 Hz to 1.5 kHz, scaled by
the heavier mass and the weaker same-signed radiation weight of the pair. It only radiates, so
strings and bridge are unchanged and models without body modes render as before. Open: the
filter Q of 5 and the frequency range are fixed, not fitted to a measured body.

Tail silence and denormal handling (`wingfret-acoustic-core`): decoupling the `-120 dBFS`
`is_silent()` query from block-boundary short-circuiting and flushing `f32` subnormals eliminated
block-size tail divergence and multi-million subnormal tail counts, but revealed two performance
costs when measured on long renders: waiting for exact zero (`-480 dBFS`) kept the bank active
for ~80–115 s after an undamped chord dropped below `-120 dBFS`, and unconditional per-sample
flushes added ~12% CPU on a sustained 60 s strum. Moving deterministic per-sample sleep to
`-180 dBFS` (60 dB below `-120 dBFS`, clearing residual string and bridge state after one full
delay round-trip), gating per-voice/transducer denormal flushes behind quiet-envelope thresholds,
and adding an exact-zero idle fast path in `AcousticTransducers` cut 180 s ring-out render time
by ~3.5–4.0× and pure idle cost by ~8× while preserving bit-identical block invariance, zero
subnormals, passive energy, and `0.0` sample difference above `-120 dBFS`. Future CPU baselines
should measure a decayed ring-out and simultaneous muted-release chords alongside busy and idle
passages (never asserted in CI).

Damping-ramp coefficient updates (`wingfret-acoustic-core`): stepping damping per sample while
redesigning `LossCoefs` (up to two 60-iteration binary searches) on every active sample spiked
simultaneous full-chord release blocks above the 75% real-time budget on `steel12` (~81–87% of a
128-frame 48 kHz block) and overrode `LossFilter::set_ramped(..., 32)` before its interpolation
could run. Stepping per-voice damping on a block-size-invariant `CHUNK_SAMPLES` (32-sample)
cadence, snapping damping immediately on silent/retaken voices (also preventing stale release
damping from attenuating freshly retaken attacks), and splitting coefficient dirty flags into
loss, bridge, and pitch groups (preserving unison-partner bridge-delay updates) cut worst-case
simultaneous release blocks by ~18–20× on sounding chords (~4% of a 128-frame block on `steel12`)
and >150× on silent releases while cutting 60 s muted-release throughput ~3.8×.

High-frequency fractional-delay sustain consistency (`wingfret-acoustic-core`): the third-order
central Lagrange read (`lagrange3`) had `O((pi * f / fs)^4)` magnitude droop per loop round-trip,
which compounded `f0` times per second on high-pitched strings into severe sample-rate-dependent
5–10 kHz sustain loss (up to 33.5 dB across 44.1–192 kHz on `steel6` c5 f12 E5 and 25.0 dB on
`uke4-tenor-low-g` c3 f8 F5 through the six-mode test body). Switching `AcousticBank` (main voice
and `TailVoice`) to an internal passive seventh-order central Lagrange read (`lagrange7`, taps
`k - 3..=k + 4`, `max_loop = delay_len - 6`, startup periodic fill extended to `last + 4`, leaving
F00 `wingfret-core` unchanged) cuts the 44.1–192 kHz 5–10 kHz sustain span from 33.54 to 2.26 dB
on `steel6` c5 f12 E5, 19.16 to 1.51 dB on `steel6` c5 f0 E4, 24.95 to 1.62 dB on `steel12` c5 f12
E5, 25.00 to 1.69 dB on `uke4-tenor-low-g` c3 f8 F5, and 15.99 to 1.05 dB on `uke4-tenor-low-g` c2
f12 E5, with unchanged pitch (`<= 0.14` cents across all five rates) and bit-identical block-size
invariance (`128` vs `511` at 48 kHz). Regression tests cover `lagrange7` passivity, slot-0 wrap
bounds, min/max loop bounds with `TailVoice` retake swaps and moving stops, and five-rate E5
sustain consistency; 48 kHz 10 s chord-strum CPU moves from 1.52% to 2.02% RT on `steel6` and
2.66% to 3.18% RT on `steel12` (still far below budget).

In local six-mode body trials, isolated open G3 exceeded the ±1 cent target on
both steel models. Test phase correction or reduced coupling near resonance
and repeat the pitch measurements after fitting string losses.

## How the comparisons are made

- Render the same notes (six pitches per string set, velocity 0.8, DI, effects off) through the
  reference and through Wingfret in both string models, headless in a host.
- Level convention: median note peak at −16 dBFS.
- Band comparisons use a power mean over the notes as well as a median of dB differences, because
  pickup nulls bias the median.
- Tests in this repository stay metrics of our own model (pitch, decay, energy, level, CPU); no
  reference audio is kept in it.
