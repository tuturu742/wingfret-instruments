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

* Start with modules where practical. Create `wingfret-acoustic-plugin` for the new
  binary. Keep its siblings under `crates/*` in the same workspace. Only adapters import
  nice-plug. Keep framework-dependent UI bindings there and share colours, geometry and
  control descriptions as plain data.
* Keep model units, tuning, fingering and parameter interpretation in each family.
  A drum kit has neither frets nor a reason to inherit the electric `Kind` enum.
  Keep acoustic definitions separate from existing serialized `InstrumentDef` values.
* Extract delay interpolation, passive filters, modal banks or metering into small leaf
  libraries after two consumers pass the same contract tests. Share event timing and
  bounded storage where semantics agree. Share no global mutable audio state.
* Keep fitting, file decoding, plots and reference analysis in offline tools. Render the
  same performance path as the plugin. Build each family alone and in the full workspace.

## Audio contract for review

```text
host events -> sample offset ordering -> family gestures -> excitation
    -> resonator and feedback -> transducers -> mix and optional buses -> host
editor -> validated state prepared off thread -> block boundary activation
audio -> bounded display snapshots -> editor
```

Illustrative Rust boundary for a headless slice. Each family supplies concrete types.

```rust
struct Timed<E> { offset_samples: u32, event: E }
trait Engine {
    type Capacity;
    type Event;
    type Error;
    fn prepare(rate_hz: f64, limits: Self::Capacity) -> Result<Self, Self::Error>
        where Self: Sized;
    fn render(&mut self, events: &[Timed<Self::Event>], out: &mut [&mut [f32]]);
    fn reset(&mut self);
}
```

The caller provides equal-length channels in declared bus order and stable, ordered
events in the half-open block interval. Split oversized blocks and rebase offsets,
preserve same-offset host order, and carry boundary events into the next span.
Handle zero frames without advancing time. Stream events in bounded chunks. Reserve
release capacity and force a bounded all-notes-off on unrecoverable overflow.
Reject malformed routes before indexing. Reset clears histories, pedals and held notes.

Prepare sizes delay lines for minimum pitch and maximum rate, allocates voices, modes,
scratch space, event storage, oversampling and optional buses. Reject excessive definitions
before activation. At capacity steal the quietest released voice first, then oldest active
with a short bounded fade and deterministic ties. Protect paired voices together.
No allocation, final heap drops, locks, logging, system calls or I/O on the callback.
Publish a prepared slot index at a block boundary, acknowledge retirement to a worker,
and coalesce edits if both slots are busy. Budget overlap or fade through silence.
Smooth continuous automation. Report fixed algorithmic latency to the host before
processing and align parallel paths. Preserve physical arrival delays as musical time.

## Compatibility and migration

| Existing class | CLAP ID | VST3 bytes as ASCII |
|---|---|---|
| Wingfret Guitars | `io.github.wingfret.guitars` | `WingfretGuitars1` |
| Wingfret Bass | `io.github.wingfret.bass` | `WingfretBass0001` |

1. Snapshot both formats, parameter IDs, ranges, defaults, bus order, factory discovery,
   preset locations and projects with automation and embedded definitions. Keep the
   `Wingfret Guitars` bundle filename for both classes. Preserve all existing file paths.
   The workspace repository URL changes the plugin website metadata on rebuild.
2. Build Acoustic alongside F00. Register each new bundle's filename, vendor, CLAP ID,
   16-byte VST3 ID, state version and preset namespace centrally before distribution.
   Test uniqueness in CI across all bundles. Add per-package bundler entries, build,
   validator and install matrices. Installing or removing one must leave siblings intact.
3. For new products store family ID, schema version, model ID, embedded validated
   definition, parameter values by persistent key and deterministic variation seed.
   Migrate older versions in explicit steps off thread. Supply defaults for missing
   optional fields. Clamp bounded values, reject nonfinite/oversized data, unknown
   required versions and foreign families atomically, retaining the current sound.
   Retire parameter IDs permanently. Keep display names independent of storage keys.
4. Extract one shared component per follow-up with both consumers and an F00 regression
   report. Revert that extraction if recall or metrics regress. Do not rewrite old
   projects or require a new bundle to open them.
