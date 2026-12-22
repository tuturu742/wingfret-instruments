# Changelog

All notable changes. Versions follow [Semantic Versioning](https://semver.org/). Before 1.0, minor
versions may change the sound; plugin IDs, parameter IDs and saved state stay compatible.

## 0.1.0 (unreleased)

First preview: two plugins, **Wingfret Guitars** and **Wingfret Bass** (CLAP and VST3, Linux x86_64,
glibc 2.35 or newer).

### Tuning presets
- A Tuning menu beside Instrument: Standard, Drop D, Double drop D, Drop C, C standard, half and
  whole step down, DADGAD and the open tunings on six strings, the seven-string's own rows, and
  Drop D on the four-string bass. "Semitones per string" moves single strings by whole semitones
  on top of the preset, and "Return to preset" clears those alone. The fretboard and the fingering
  follow. The tuning is saved with the project, and no factory preset carries it. Choosing
  another instrument and coming back gives the built-in one in Standard; loading the project
  again brings its tuning back. A semitone the instrument cannot take is refused with the reason.
  The saved state is at version 2; sessions saved at version 1 load as Standard with no offsets.

### Noctule sustain
- Shortened the three extended strings’ sustain and lengthened the upper strings’
  sustain against the nine-string reference. Reduced pitch pull around body resonances.

### Bass sustain
- Vesper’s low B and E strings fade faster and its upper strings sustain longer.
  Retuned the bridge humbucker and reduced the early loss of middle C in Waveguide.
  Across 114 picked notes, mean fade error against the five-string reference fell by about half in both models.
- Tawny’s upper G string rings longer in both models. Retuned its pickup resonances and
  shortened low G in Waveguide to follow the dual-pickup reference more closely.
- Adjusted Serotine’s Waveguide body resonances so D♯3 and E3 fade faster. The change
  brings ascending runs closer to the split-coil reference. These notes sustain longer in the descending
  reference. Modal is unchanged.
- Retuned Tawny against the dual-pickup reference and Serotine against the split-coil reference. Both sustain longer,
  especially around middle C in Waveguide. Serotine's split coil has a brighter attack.
  Across 14 fingerstyle notes, mean fade error fell by 46–61% depending on the bass and model.

### Playback and preset fixes
- Humanised notes follow their keyswitches and CLAP voice releases. Panic preserves earlier
  audio in the block and cancels pending starts. Switching the strummer ends held notes.
- Lookahead gathers the same chord across host buffer sizes. Pick snap ends at the same sample.
- New guitar instances use keyswitches from MIDI 0 to leave the extended low strings playable.
- Factory presets reset pickup, damping, string and strummer controls. An unavailable user IR
  clears the previous cabinet, including when a project loads during playback.
- The fretboard follows selection while the host is paused. The editor reports instrument file
  warnings and updates rejected-note counts even when the fingering stays the same.

### Instruments
- Physically modelled strings, no samples. Guitars: Wren (6-string), Kestrel (7), Noctule (9,
  multiscale), Swift (three single coils), Rook (24.75" scale, two humbuckers), Linnet (slanted
  bridge single coil, covered neck pickup). Basses: Tawny (4-string), Vesper (5-string, low B),
  Serotine (4-string, split-coil pickup). Instruments are TOML files. Each instrument has its own outline.
- Noctule's neck pickup moves 44 mm towards the bridge to clear the last fret at all shifts.
  This changes the tone of the neck pickup, including blends in existing projects.
- Fretless switch for any instrument: the fingertip stops the string (softer, faster-dying highs),
  slides glide instead of stepping over frets, the board is drawn without frets. Factory preset
  "Vesper Fretless".
- Two string models: Waveguide (default; light on CPU, bridge coupling and sympathetic ringing) and
  Modal (every partial tuned and damped exactly, about four times the CPU). They agree in level,
  decay and brightness within about 2 dB.
- String decay measured against guitar and bass reference DIs. The low partials sustain for
  10 to 15 s. The decay rate rises to about 1 kHz and levels off, so partials at 3 to 6 kHz
  ring for about 3 s. Instrument files give
  `t60_low_s`, `t60_high_s` (the highest partials) and `loss_corner_hz` per string.
- Tone matched to the same references: a pick or fingertip takes a moment to let go of the string
  (0.2 to 0.6 ms for a pick, 0.9 ms for a finger, rounding the pluck in both string models), and the
  pickups' resonances are those of pickups loaded by a cable (2 to 3.4 kHz on the guitars, about
  1.5 kHz on the Tawny). The Vesper is darker than an active bass.
- Strings switch, Standard or Heavy, for every instrument and both string models. Heavy uses the
  measured difference between the picked five-string and split-coil basses. Middle partials
  (150 Hz to 1.2 kHz) decay about a quarter sooner. The lowest partials keep their sustain.
  Strings are a little stiffer (inharmonicity x1.3) and thicker under the pick
  (gauge x1.15). A heavy Tawny matches the five-string reference's decay within 0.7 s per band up to 2.4 kHz.
- Magnetic pickups (single coils and humbuckers, selector), an under-saddle piezo with its own output
  and a Piezo Mix, fret buzz, finger noise and string squeak.
- Every instrument plays at the same DI level.
- Notes start a few cents sharp and settle in about a second, as on a real string stretched by
  its own swing: most on wound strings and hard notes, set per instrument from the sampled
  references (`pluck_glide_cents`), scaled by "Pitch Glide" (0 % = dead in tune from the start).
- Each six- and seven-string guitar has its own sustain per string, fitted to its sampled
  reference (how much a note fades in two seconds was 2.7 to 5.8 dB off across 14 notes, now 1.7
  to 3.0 dB). Notes high up the neck fade sooner on the Wren and a little on the Swift
  (`fretted_decay_per_khz`), as on their reference DIs. The other references do not show it.
- The highs of wound strings die sooner the higher they are (Wren, Swift, Rook, Linnet): low notes
  no longer keep ringing at 4 to 8 kHz for a second or more, which the references do not do.
- Picked notes start brighter than they ring on: above 3 kHz the first moments are up to 7 dB
  stronger and settle within 0.2 s, as on the reference picked takes (4 to 9 dB over Wingfret before).
  Harder notes and harder picks snap more.
- Strings swing in two planes (both string models): the second is quieter, a tenth of a hertz off
  and longer-lived, so partials beat slowly and stray from a straight decay by about 1 dB, as on
  the reference takes (0.5 to 1.9 dB). "String Beating" sets how much of it plays; 0 % is one plane.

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
- Factory presets: 41, at least three for every instrument (a plain DI, clean, driven and
  lead or strummer sounds; Heavy-string presets for the Kestrel, Noctule and Tawny).

### Interface
  They also come as preset files (`presets/` in the download): VST 3 `.vstpreset` files and CLAP
  state files, for hosts that list presets themselves.
- The instrument drawn to scale (wing bodies, feather headstocks), showing what is played where;
  left-handed view; every parameter in tabs.

### Fixed during development (from the code audit, the genre demos and the sampled references)
- Highs died within half a second (a one-pole loss filter keeps cutting harder with frequency);
  basses and guitars sounded plinky, then dull.
- The Waveguide rang up to 13 dB brighter than the Modal model, for the whole note: a pluck left
  the loop filters at rest, so the wave stepped into them, and a step excites every partial.
- Pinch harmonics clicked (up to 14 dB above a note's peak) and came out weak: the touching thumb
  pulled the bent string straight, in one sample. The finger of a harmonic or a pinch is now on the
  string as the pick lets go, and dampers resist motion only.
- Slaps and pops peaked about 18 dB above a finger note, into the limiter; now about 12 dB.
- The piezo was wired out of phase with the magnetic pickups: a blend (Piezo Mix between 0 and
  100 %) partly cancelled them. Half way was 3 to 5 dB quieter than either end, and at 60 % a
  Wren lost about 4 dB everywhere and a Tawny 8 dB of its low end. It is now wired in phase:
  the blend is as full as either end or fuller.
- With the humaniser on, a repeated note could be cut by the note before it: that note's
  note-off, delayed as much as its start, could land after the next note began. Doubled
  tremolo and eighth-note guitars came out with notes 10 dB down or silent, at random.
- A note played on a quiet string at a new fret could ring with a fizz: the stiffness filter was
  still gliding to the new fret's setting when the pluck loaded it.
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
- The waveguide bass sounded "farty", a pulse train: its stiffness filter sat at the bridge, too
  short to make a low string inharmonic, with the bridge pickup inside it. It now sits at the nut end
  of the loop with twice the stages, fitted up to partial 80. The bass's high partials no longer pulse
  with the fundamental (-8.5 dB of modulation, reference -10.6, the modal bank -9.9; it was -4.1). Tawny
  and Serotine's body resonances moved up 25 % to keep their brightness against the split-coil reference.
- Every pluck clicked through the piezo (both models): the pluck sets the bent string at once,
  and with it the whole static load on the saddle, a step the piezo turned into a bright tick
  on every note ("harsh, like clipping" in the fingerstyle ballad). The load now comes in over
  20 ms, as under a finger or pick; the >4 kHz energy of a pluck's first 5 ms fell 10 dB. In the
  waveguide, each fret of a hammer-on, pull-off or slide also moved the loop's read point by up
  to 16 samples at once (the dispersion filter's new delay); it now follows the filter's
  32-sample coefficient ramp (10 dB less >4 kHz in a bass hammer-on through the piezo).
- Slap and pop were 30 dB too bright against the split-coil reference (presence over the fundamental in the
  first 100 ms): the thumb was an instant, narrow strike that drove every partial nearly equally,
  a steady buzz instead of a slap. A strike now has a contact time (thumb 0.6 ms, pop 0.45 ms):
  the wave runs away from the contact meanwhile, which softens it. Both models use the same
  profile. Slap and pop now match the reference within 1 to 3 dB, in the attack and in the sustain.
- Natural harmonics in the modal bank were purer than any string: the partials the finger damps
  fell 90 dB (reference guitar 41 to 55 dB), the synthetic intro of the folk demo. A firm
  fingertip is nearly a clamp that reflects more than it absorbs; the modal bank now absorbs
  r / (1 + r)^2 of the small-damper rate, and those partials fall 46 to 59 dB, as in the
  waveguide.
- A chord whose keys arrive one by one inside the strum window plucked some strings two or three
  times at the same instant (the shape changing under the stroke): the old pluck and the new one
  both sounded, a dead stroke stacked three deep or a note from a loop of the wrong length on top
  of the right one. Now the last pluck of a string at one instant replaces the others. A strummed
  bass chord was up to 2 dB louder, with a harder attack, than its notes played alone.
- Neck pickups were 3 to 7 dB dark from 640 Hz to 10 kHz against the reference neck DIs, which no
  pickup resonance could fill: the guitars were picked too far from the bridge. Pick Position
  now defaults to 90 mm on guitars (was 110 mm), the best fit over Swift, Linnet and Rook on both
  pickups against their respective DIs (band error 3.4 -> 2.2 dB rms) and the Wren against its reference
  (4.3 -> 3.2 dB). The Kestrel and Noctule bridge pickups are refitted at that position against
  the extended-range references (2.2 kHz Q 0.7; 3 kHz Q 1.5). Guitar outputs and piezo trims are
  lowered 1.1 to 2.4 dB to keep the DI level. Saved projects keep their pick position.
- The Linnet's bridge pickup was 4 to 11 dB brighter than the reference bridge DI from 2.5 to
  10 kHz, most of it in the attack. Its resonance is now 2.8 kHz, Q 1.8 (was 3.9 kHz, Q 2.3):
  within 2.5 dB from 320 Hz to 10 kHz.
- The Kestrel's bridge humbucker was 7 to 8 dB brighter from 1.25 to 5 kHz than the active
  pickup reference DI. Its resonance is now broad and low (1.8 kHz, Q 0.6),
  within about 2 dB from 160 Hz to 5 kHz; output and piezo trim raised 2.9 and 1.9 dB to keep the DI
  level. The nine-string reference already matches the Noctule's bridge within 3 dB.
- A pick held every string for the same time, so the guitars were 4 to 14 dB dark from 1.25 to
  5 kHz against the reference DIs across all pickups, while the picked Vesper
  was already 3 to 6 dB bright against the five-string reference. The pick now holds a string longer the thicker it
  is (0.30 ms per mm of diameter, less 0.08 ms; Pick Hardness adds up to 0.4 ms as before). Bridge
  pickups are within about 2.5 dB from 640 Hz to 5 kHz; neck pickups gained 4 to 9 dB there (3 to
  6 dB short still). Guitar outputs and piezo trims are lowered 0.9 to 1.9 dB to keep the DI level.
- The Wren's low partials died about a quarter too soon against the reference bridge and neck
  DI takes (0 to 600 Hz: 13.4 / 10.7 / 8.3 s against 15.4-17.9 / 11.4-14.9 / 9.2-10.0 s). Its
  low-partial decay is 25 % longer (16.5 / 12.8 / 9.1 s); the upper partials are unchanged. Swift, Linnet and
  Rook (built from the Wren) were as short against their respective DIs and take the same change.
- The Vesper was measured 12 to 16 dB darker than the picked five-string reference.
  With a pick, the Vesper is within -2 to +6 dB of it in every band. The reference’s middle partials
  (150 Hz to 1.2 kHz) die about a quarter sooner than the split-coil reference's and the Tawny's; the Vesper now
  follows it (loss corner 600 Hz, low partials 8% longer), within 0.6 s per band up to 2.4 kHz.
  The dual-pickup bass DI was 7 to 13 dB darker than the split-coil reference above 640 Hz.
  The pickup selection was unknown, so that pass kept Tawny tuned to the split-coil reference
  (within 1.5 dB from 160 Hz to 5 kHz and about 1 s per partial).
- Every released note clicked in the waveguide: the damper deepens the loss filter, whose delay
  grows by up to 9 samples, and the loop's read point and the pickups' cells followed it within a
  few samples. The click ran round the loop, 14 to 23 dB over the ringing highs above 4 kHz: the
  "farty" fast bass lines and chirping palm-muted chugs of the metal and djent demos. The bank
  now follows that delay at 0.02 cells per sample and glides the loss filter's coefficients
  between redesigns; the highs fall at a release as in the modal bank. A fret change (hammer-on,
  pull-off, tap, slide) moved the read point by up to hundreds of cells at once, a Doppler chirp:
  it now moves at most half a cell per sample (pull-offs 21 dB less bright above 4 kHz).
