# Wingfret Guitars

Physically modelled guitar and bass instrument plugin. No samples: every string is simulated.
Built in Rust, exported as CLAP and VST3, Linux first. Licence: GPL-3.0-or-later.

Instruments: **Wren** (6-string), **Kestrel** (7), **Noctule** (9, multiscale), **Tawny** (4-string bass),
**Vesper** (5-string bass).

Main use: a clean instrument-level DI signal for an amp or capture plugin (Neural Amp Modeler,
TONE3000 captures).

> Status: early development. See [docs/implementation-plan.md](docs/implementation-plan.md).

## Layout

| Path | What |
|---|---|
| `crates/wingfret-core` | DSP: delay lines, waveguide string bank, bridge, pickups, safety |
| `crates/wingfret-instrument` | Instrument definitions (TOML), validation, schema versions |
| `crates/wingfret-perform` | Input handling, fingering, scheduler, articulations |
| `crates/wingfret-plugin` | Plugin shell (nice-plug, CLAP + VST3) and GUI |
| `crates/wingfret-cli` | `wingfret` command: offline renders and analysis |
| `instruments/` | Instrument files |
| `docs/` | Architecture and plan |

## Build

```sh
cargo test --workspace
cargo run --release -p wingfret-cli -- --help
```

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).
