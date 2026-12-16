# Wingfret Guitars: roadmap

What is still to do, most useful first within each part. `docs/implementation-plan.md` records how the
milestones were built; this file looks forward. Last updated 2026-12-15, at main `6ea3074` (after #55),
version 0.1.0, no release tag.

## 1. Where the sound stands

The instruments are tuned against DI renders of sampled instruments (Ample Sound, effects bypassed).
Each Wingfret instrument has one reference:

| Wingfret | Reference | Notes |
|---|---|---|
| Swift | Guitar SC | bridge and neck |
| Linnet | Guitar TC | bridge and neck |
| Rook | Guitar LP | bridge and neck |
| Wren | Guitar VC | bridge and neck; the VC's neck pickup is a humbucker, the Wren's a single coil |
| Kestrel | Metal Eclipse | bridge only (the reference exposes one pickup) |
| Noctule | Metal Hellrazer | bridge only |
| Tawny | Bass P | fingers |
| Vesper | Metal R | pick, bridge pickup |
| Serotine | none yet | |

Measured on 2026-12-12 through the installed plugin, Wingfret against its reference:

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
   and the Tawny (the Modal one is mostly within 3 dB). The loss filter's top is too steep.
4. **Basses on loud notes:** Tawny 7 to 12 dB short at 1.25 to 5 kHz, Vesper 7 dB short at 1.25 to
   2.5 kHz. Their tails are the other way: Tawny 2 to 5 dB and Vesper 6 to 13 dB too strong above
   600 Hz.
5. **Noctule, Tawny, Vesper and Serotine are not refitted** for per-string sustain (#54) and
   wound-string highs (#55). The Noctule's attack at 2.5 to 5 kHz reads +8 to +10 dB as a median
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
17. **Picked Tawny, bridge pickup, is about 10 dB too bright above 1.6 kHz** in a metal mix. Tune it
    when a Jazz-Bass-style reference is available (the owner plans to add one), and use that
    reference for the Serotine too.

## 3. Engine and performance

1. **String Beating doubles the string cost.** Run the second plane at a lower partial count, or only
   for strings that are ringing above a level, to win most of it back.
2. **Pick snap is a shelf on the string output,** not part of the pluck. A pluck model that puts the
   energy into the string would also brighten the sympathetic strings and the piezo correctly.
3. **Dispersion-aware waveguide excitation** (the Waveguide is 2 to 6 dB brighter than Modal on
   guitars, 9 to 15 dB on basses; the owner accepted this as each model's character, so optional).
4. **Compare the DI level with real NAM and TONE3000 capture input levels** (open since M1).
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

## 4. Plugin and presets

1. **Check the exported preset files in a host** (`.vstpreset`, `.clap-state`); they have never been
   loaded in one. In Spinus the folder must first be added under the channel's Preset files.
2. **Re-check preset levels.** The guitars are about 2 dB lower in RMS for the same peak since #53,
   so every amp preset is driven a little less.
3. **Review the [revised outlines alongside Kestrel](../design/proposals/wing-studies/kestrel-study/outline-study.pdf).**
   Rook, Swift and Linnet still share Wren's outline, and Serotine uses Tawny's. Redraw
   Noctule and Vesper while keeping Vesper's offset. Noctule's neck pickup overlaps the
   fretboard. Audition the proposed 44 mm move towards the bridge and check clearance
   over the full pickup shift range before adopting it.
4. **Slide is easy to miss:** it is a keyswitch (base + 3). Consider showing the keyswitches on the
   editor's keyboard strip.
5. **Default guitar keyswitch base (`24`) overlaps Noctule and Kestrel low strings** (MIDI 25, 30,
   35) and `keyswitch_base` max (`123`) can push keys past MIDI 127. Consider per-instrument default
   keyswitch base or moving the guitar default below C#1.
6. **Preset reset completeness & idle-host fretboard refresh:** `Preset::visit()` leaves several
   sound-shaping parameters (`coil_split`, `pu_*`, `damping`, `pitch_glide`, `string_beating`,
   `strum_*`, per-string slots) untouched, and changing Instrument/Preset while host audio is
   paused does not update the fretboard until `process()` runs. Also surface instrument validation
   warnings in the GUI (`architecture.md` §5.4).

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

## How the comparisons are made

- Render the same notes (six pitches per string set, velocity 0.8, DI, effects off) through the
  reference and through Wingfret in both string models, headless in a host.
- Level convention: median note peak at −16 dBFS.
- Band comparisons use a power mean over the notes as well as a median of dB differences, because
  pickup nulls bias the median.
- Tests in this repository stay metrics of our own model (pitch, decay, energy, level, CPU); no
  reference audio is kept in it.
