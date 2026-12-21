# Evidence for promotion and release

## Proposed common measurements

**Reference machine · A0a and A8b.** Run Wren, Noctule, Vesper and later
`steel12-sustain` in release mode under the [benchmark lock](review.md). Pin to
one CPU with `taskset`. Record CPU, governor, OS, compiler, flags, SHA, fixture,
seed, rate and frames in JSON. Warm up 10 s then measure five 60 s runs with a
wall timer outside each callback. Log median, p99, maximum µs, missed deadlines
(elapsed ≥ frames / rate), peak memory, voices and latency. Investigate unrelated
load before repeating anomalous runs. Report all runs.

* At 48 kHz / 128 frames target median of run p99s below 25% of block time
  (0.667 ms), worst below 75% (2 ms) and zero misses. Also target steel12 p99
  ≤ 4× the same-machine six-string Wren strum. At 96 kHz / 32 frames require
  zero misses and worst below 90% of deadline. Other points test correctness.
* Compute baseline p99 spread as (max − min) / median across the five runs.
  Above 3% repeat under quieter conditions or report inconclusive. Block extraction
  when median p99 increases by more than both 15 µs and max(5%, 3 × spread).
  Always investigate missed deadlines independently.

**CI · A0b and A0c.** Exercise 44.1, 48, 88.2, 96, 176.4 and 192 kHz for F01.
Reject preparation outside 44.1–192 kHz including 384 kHz. Leave F00's current
rate behaviour intact. Check deterministic metrics, allocations and frees, state
round trips, registry uniqueness and both validators. For each model render the
same seeded strum, bend, pedal and panic stream through 32, 128, 512 and irregular
partitions. Require bit-identical audio and event logs on the same build and machine,
including smoothing and random draws. Test silence, dense ties, long tails and resets.

* Measure settled pitch within ±1 cent for deliberately tuned fundamentals with
  modulation and detune disabled. For inharmonic or noisy voices measure modal peaks,
  band energies and onset envelopes. Record decay by band, RMS, peaks and DC. Target
  factory demos and velocity-1 full strums below −1 dBFS without limiter intervention. Compare matched signals at equal loudness.
* Bound excitation and verify passive loop filters. Check stored energy after removing
  all external drive, including energy injected by parameter movement. Test extremes,
  denormals, NaN, infinity, corrupt files and rapid changes. Require finite output,
  deterministic resets and no panics. Compare metrics instead of golden waveforms.

## Calibration and listening

**Proposed source · pending confirmation.** Use two owner-authorized measurement sets,
`steel6-ref-01` and `nylon6-ref-01`. These are capture requests, not existing assets.
Before fitting, document instrument, scale, installed string set, manufacturer tension
data or measured mass per length, permission and capture conditions. Record muted-string
bridge taps with a fixed mic for body peaks and decay, plus open notes, octave stops
and chords at three dynamics. A calibrated force and velocity measurement is needed
for absolute admittance. A mic alone gives relative response. Mark effective masses
as fit parameters until independently measured. If captures are unavailable, propose
a specific published measurement set for owner approval with citation, units and
provenance. Synthetic fixtures unblock A3 arithmetic only. R1 and A8 require real data.

**Listening · owner and independent peer.**

Choose a documented playing gesture, tuning, construction, pickup or mic position
and room condition. Record or measure with permission. Fit onset, pitch drift, spectral
balance and decay on one set. Reserve different notes, dynamics and phrases for validation.
Keep commercial comparisons, owner Spinus profiles, learning data and exports local.
Share reproducible synthetic inputs and original cleared renders only.

For each family listen solo and in a mix. Randomize level-matched A/B order, include a
repeat, and collect independent notes from a player and a peer on attack, transitions,
tail and controller response. Log timestamped defects and repeat corrected passages.
An unresolved reproducible playability failure blocks promotion. The owner judges final
sound readiness. Sound PRs describe before and after renders with identical gestures.

## Release checklist

- [ ] Family experiment and playable slice pass their brief. All promised variants have
  factory examples, expressive mappings, keyboard-only alternatives and documentation.
- [ ] Format, strict Clippy, workspace tests, family metrics and performance report pass.
  Validate both Linux bundles with the project CLAP validator and VST3 pluginval at
  strictness 8. CI skips GUI tests. In isolated Spinus open each format at 100%
  and 150% scaling, resize to both limits during playback, switch presets, close
  and reopen three times. Verify focus, control response, state and redraw.
- [ ] Scan alongside existing products in an isolated hidden Spinus session using
  temporary data. Load old projects, automate, save, reopen, render offline and compare
  live timing. Verify main and auxiliary routing, bypass, panic, factory discovery,
  preset migration, clean uninstall and rollback. Leave running sessions untouched.
- [ ] Record source, author, licence, modifications and redistribution permission for
  dependencies, measurements, fonts, graphics, presets and demo material. Require
  GPL-3.0-or-later compatible dependencies. Hold unclear assets out of the release.
  Follow the [owner naming check](../name-check.md) before publication.
- [ ] Draw original silhouettes and controls using the [palette](../palette.md),
  Kestrel's restrained wing curves and functional instrument geometry. Avoid tracing
  commercial bodies, headstocks, logos or layouts. Review source sketches, outline
  alignment, component clearance, focus order, contrast and readable labels at each scale.

## Risk register

| Trigger | Responsible task | Response |
|---|---|---|
| Old session changes tone or loses automation | A0a | Block integration, bisect against A0a and revert the extraction |
| Growing undriven energy or discontinuities | A1 | Isolate the feedback path, bound drive and repeat stress sweeps |
| Dense chords miss deadlines | A8a | Profile by stage, simplify modes or reduce advertised capacity before release |
| Two agents change a shared signature | A0b | Pause dependents and resolve on the owning contract PR |
| Host ID collision or preset overwrite | A7a | Stop installation and correct unpublished namespace |
| Listening differs from metric ranking | A8a | Add held-out gestures and investigate the missing cue |
| Unclear rights or visual similarity | A7c | Replace the asset and repeat owner review |
| Native host or signing unavailable | A0c | Leave that target experimental |
