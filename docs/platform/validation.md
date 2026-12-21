# Evidence for promotion and release

## Proposed common measurements

A0 records CPU model, governor, OS, compiler, revision and build flags for a reference
Linux machine. Use release builds, warm up for 10 seconds, then collect three 60-second
runs per stress fixture with the timer outside the callback. Report median, p99, worst
block, missed deadlines, peak memory, active voices and latency. Separate host scheduling
interruptions from reproducible DSP spikes. Publish the exact commands and MIDI seed.

* Start at 48 kHz and 128 frames, a 2.67 ms deadline. Target p99 under 25% of a core's
  block time (0.67 ms) per fully active instance and worst under 75% (2 ms) with zero
  misses in controlled runs. Revisit per family with evidence. Stop an extraction for
  a reproducible F00 p99 regression above 5% against its same-machine baseline.
* Exercise 44.1, 48 and 96 kHz with 32, 128, 512 and irregular frame counts. Include
  silence, repeated notes, maximum sustain, dense simultaneous events, automation,
  stealing, transport reset and long tails. Check equivalent timing across partitions.
  Instrument allocation and deallocation in tests and audit callback call graphs.
* Measure settled pitch within ±1 cent for deliberately tuned fundamentals with
  modulation and detune disabled. For inharmonic or noisy voices measure modal peaks,
  band energies and onset envelopes. Record decay by band, RMS, peaks and DC. Target
  factory demo peaks below −1 dBFS at default mix. Compare matched signals at equal loudness.
* Bound excitation and verify passive loop filters. Check stored energy after removing
  all external drive, including energy injected by parameter movement. Test extremes,
  denormals, NaN, infinity, corrupt files and rapid changes. Require finite output,
  deterministic resets and no panics. Compare metrics instead of golden waveforms.

## Calibration and listening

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
  strictness 8. Exercise editors separately, including resize, scaling and reopening.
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

| Trigger | Responsible lane | Response |
|---|---|---|
| Old session changes tone or loses automation | Compatibility | Block integration, bisect against A0 and revert the extraction |
| Growing undriven energy or discontinuities | DSP | Isolate the feedback path, bound drive and repeat stress sweeps |
| Dense chords miss deadlines | Performance | Profile by stage, simplify modes or reduce advertised capacity before release |
| Two agents change a shared signature | Integration | Pause dependents and resolve on the owning contract PR |
| Host ID collision or preset overwrite | Packaging | Stop installation and correct unpublished namespace |
| Listening differs from metric ranking | Calibration | Add held-out gestures and investigate the missing cue |
| Unclear rights or visual similarity | Design | Replace the asset and repeat owner review |
| Native host or signing unavailable | Portability | Leave that target experimental |
