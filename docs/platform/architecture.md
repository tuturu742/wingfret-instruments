# Proposed platform architecture

Read the [current design](../architecture.md) for the electric implementation. Its
[implementation history](../implementation-plan.md) remains specific to that engine.

## Workspace boundaries

Today `wingfret-plugin` owns framework integration. `wingfret-perform` translates
performance into `wingfret-core` operations. Both depend on `wingfret-instrument`.
`wingfret-cli` renders and measures offline. `xtask` packages the plugin.

Proposed dependencies, with arrows pointing to dependencies, repeated per family F.

```text
F-plugin -> F-perform -> F-core -> F-definition
                |                     ^
                +---------------------+
F-core -> reusable DSP primitives
F-perform -> bounded event utilities
F-plugin -> framework + editor helpers
offline tools -> F-perform + F-definition + measurement libraries
```

* Electric keeps its package names. New families use `wingfret-<family>-{def,core,perform,plugin}`.
  Acoustic starts with all four. Earlier studies can use modules in a standalone study crate.
  Keep framework bindings in adapters. Share plain geometry and control descriptions.
* Keep model units, tuning, fingering and parameter interpretation in each family.
  A drum kit has neither frets nor a reason to inherit the electric `Kind` enum.
  Keep acoustic definitions separate from existing serialized `InstrumentDef` values.
* Extract delay interpolation, passive filters, modal banks or metering into small leaf
  libraries after two consumers pass the same contract tests. Share event timing and
  bounded storage where semantics agree. Share no global mutable audio state.
* Keep fitting, file decoding, plots and reference analysis in offline tools. Render the
  same performance path as the plugin. Build each family alone and in the full workspace.

## Transitional dependencies

A0b places `AcousticDef`, `CourseDef`, `BridgePortOutput`, `AcousticEvent` and
control keys in the acoustic definition crate. No DSP or framework dependencies there.
Outside A0d, A1–A7 keep electric instrument, core, perform and plugin sources read-only. Verify
with `git diff --exit-code origin/main...HEAD -- crates/wingfret-{instrument,core,perform,plugin}`
in Bash after fetching the base. A1 pins contract tests for DelayLine, lagrange3,
LossFilter and Dispersion before A0d moves them.

For the steel slice, acoustic-core may depend on electric `wingfret-core` for its
public `delay` and `filters` modules. This temporarily pulls in `wingfret-instrument`.
Keep electric types private to conversion code. Do not fork the modules or feed acoustic
data through electric loader limits. Build the new bridge in acoustic-core. A0d moves
proven primitives and plain config types into `wingfret-dsp-*` leaves after A0a and
the steel scan. Require both consumers' tests, F00 regressions and a final
`cargo tree -p wingfret-acoustic-core` free of electric definitions.

A0a first isolates offline `wingfret-cli/src/analysis.rs` in `wingfret-measure`
with only rustfft as a direct external dependency. Re-export as `wingfret_cli::analysis`.
Rerun unchanged CLI tests and compare known synthetic pitch, T60 and level fixtures.
A0b can test event order without this dependency. Use the same estimators for A3 and A8.

## A0b headless harness

```text
host events -> ordered spans -> gestures -> excitation -> coupled body -> transducers -> buses
prepared state -> block boundary activation -> old engine returned to worker
```

Illustrative test interface. Production adapters can use concrete types directly.

```rust
struct Timed<E> { offset_samples: u32, event: E }
struct Transport { playing: bool, pos_beats: Option<f64>, tempo_bpm: Option<f64>, jump: bool }
enum Main<'a> { Mono(&'a mut [f32]), Stereo(&'a mut [f32], &'a mut [f32]) }
struct OutputBuses<'a> {
    main: Main<'a>,
    mic: Option<(&'a mut [f32], &'a mut [f32])>,
    piezo: Option<&'a mut [f32]>,
}
trait RenderHarness: Sized {
    type Capacity;
    type Event;
    type Controls;
    type Error;
    fn prepare(rate_hz: f32, limits: Self::Capacity) -> Result<Self, Self::Error>;
    fn render(&mut self, transport: Transport, controls: &Self::Controls,
              events: &[Timed<Self::Event>], out: OutputBuses<'_>);
    fn latency_samples(&self) -> u32;
    fn is_silent(&self) -> bool;
    fn reset(&mut self);
}
```

* Validate routes and equal buffer lengths before dispatch. Missing stems keep their
  identity. Report algorithmic latency before first render, align parallel paths and
  report a live tail while any delayed event, voice or filter remains audible.
* Controls include the initial snapshot and timestamped ramp segments independent
  of note storage. Smooth per sample. Stream ordered events in bounded chunks.
  For N frames use [0,N). Split oversized blocks and rebase offsets without sorting
  ties. Queue an event at N for offset zero before the next block's events. Reject
  offsets beyond N. On zero frames apply parameter flushes, queue notes in order and
  advance no timers. On a transport jump beyond 1 ms tolerance, cancel future attacks and partners,
  preserve ringing strings, body, held notes and pedals, and reseed
  from stored seed and song position. Derive variation from the note index since reset. Test loop wrap across a sustained chord with a pending
  strum. Only reset clears every history. Test partition invariance on identical
  timestamped inputs. Record host automation granularity separately.
* Start with 1,024 events per queue, at most 768 controllers and 896 total
  non-releases. Coalesce or drop excess controls. Count rejected newest attacks
  and account for their matching releases. Use reserved release
  storage without changing playback order. Only exhaustion of release storage
  triggers bounded all-notes-off and queue clearing. Never panic on a CC flood.
* In free voice pools steal quietest released then oldest active, with stable ties
  and a bounded fade. Fretted families retake playable courses through the solver.
* Prepare all buffers, scratch, events, delay lines and modes off thread including on
  rate changes. Reject oversize definitions before activation. Follow the
  [Handover and Builder pattern](../../crates/wingfret-plugin/src/swap.rs) for
  block-boundary exchange and worker retirement. Extract shared code only under
  A0d gates. Coalesce requests by generation and budget overlap or fade through
  silence. No allocation, final heap drops, locking, logging, I/O or system calls
  in processing.

Test 0, 1, maximum and maximum + 17 frames with tied and boundary events, missing
auxes, a 10 kHz control stream, 2,000 CCs over a held chord and four times capacity
attacks followed by releases. Check counters, no stuck notes and no global reset.
Separately exhaust release storage and verify silence. Rapidly request 1,000 model
changes under allocation assertions and verify the last request wins.

## Compatibility and migration

| Existing class | CLAP ID | VST3 bytes as ASCII |
|---|---|---|
| Wingfret Guitars | `io.github.wingfret.guitars` | `WingfretGuitars1` |
| Wingfret Bass | `io.github.wingfret.bass` | `WingfretBass0001` |

**A0a** pins literal layout order for both classes. Stereo Main with 13 mono auxes
(`String 1` through `String 12` then `Piezo`), stereo alone, mono alone. Assert 13
independently of MAX_STRINGS. Snapshot parameter IDs, ranges, defaults, factory paths,
discovery and automated sessions with embedded definitions. Keep the `Wingfret Guitars`
bundle name. Exclude the changed repository URL from identity checks. The public
repository is the project website until a separate homepage is chosen.

**A0c** builds a data-only registry of bundle name, package, vendor, CLAP ID,
16-byte VST3 ID, schema version and preset namespace. Test uniqueness per class and
per bundle, disjoint preset paths and bundler coverage without linking plugin export
symbols together. Check F00 against its own exports in isolation. New adapters and
preset writers import registry constants. Switch F00 only in a gated follow-up.

**A7a** disables egui default features, uses explicitly licensed fonts and enables
nice-plug `assert_process_allocs` for debug checks. Inspect the unified feature tree
and test the sibling bundles in isolation without importing the electric plugin.

**A7** builds, validates, exports presets and archives each package separately. Run
`scripts/check-glibc.sh 2.35` per bundle. Stage copies under temporary user roots,
verify scan and recall together, then remove only files on the selected bundle's
manifest and compare sibling checksums. No system installer required. Test Windows
VST3 preset class ID field byte order against native exports and Linux fixtures before
claiming cross-platform recall.

**New state** keeps parameter values solely in framework parameter IDs. A versioned
persisted blob owns family, model key, embedded definition, mappings and seed.
The embedded definition wins over updated factory data. Migrate known versions off
thread with explicit defaults. Clamp bounded controls. Reject malformed, oversized,
nonfinite or foreign data atomically. Preserve an unknown future blob byte-for-byte
on save until an explicit instrument edit replaces it. Test schema 99 round-trip.
Never reuse retired IDs. Roll back failed extractions without rewriting projects.
