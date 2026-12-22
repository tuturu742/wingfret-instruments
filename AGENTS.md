# Rules for coding agents

Read `docs/architecture.md` (the design) and `docs/implementation-plan.md` (the order of work) first.
`docs/roadmap.md` lists what is still open; update it when an item is done or a new one is found.

1. **Real-time safety.** Code reachable from `process()` must not allocate, lock, do I/O, log or make
   system calls. All buffers are sized in `prepare()` from `Capacity`.
2. **Crate direction.** `plugin -> perform -> core`, `perform -> instrument`, `core -> instrument`.
   `core` never depends on `perform`. Only plugin adapters may depend on the plugin framework.
   Keep the electric guitar and bass adapter in `wingfret-plugin` and the acoustic adapter in
   `wingfret-acoustic-plugin`. Keep shared libraries and headless tools framework-free.
3. **Units.** Positions in metres from the bridge; vibrating length is set only by the stop (fretting);
   bends/vibrato/whammy change tension (wave speed). Harmonic nodes are fractions of vibrating length.
   Name variables with their unit when it is not obvious (`_m`, `_hz`, `_ms`, `_samples`).
4. **Never unstable.** Every loop filter must be passive; values from files are clamped on load.
5. **Tests are metrics**, not golden audio: pitch (±1 cent), decay, energy, level, CPU.
6. **Licences.** GPL-3.0-or-later; every dependency must be GPLv3-compatible.
7. **Git.** Commit as the repository-local identity (never a personal one). One topic per pull request;
   sound changes include before/after renders described in the PR.
8. `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`
   must pass before pushing.
