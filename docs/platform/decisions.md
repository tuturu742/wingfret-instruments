# Decision log

Use IDs in review threads. Preserve superseded entries and link their replacement and
owner decision. A proposed default can change until the owner records acceptance.

| ID | Status | Decision and consequence |
|---|---|---|
| D01 | Owner confirmed | Wingfret Instruments umbrella and GitHub rename. Keep checkout path, plugin identities, preset paths and session compatibility. |
| D02 | Owner confirmed | One Rust workspace, shared libraries and separate family bundles. Preserve the existing electric pair together. |
| D03 | Owner confirmed | Linux CLAP and VST3 first. Design for portability now, Windows and macOS later. |
| D04 | Owner confirmed | One open draft for alignment. See D15 for the change in visibility. Split implementation between agents and cross-review each contribution. |
| D05 | Owner requested | Acoustic covers steel and nylon six-strings, twelve-string and ukulele. |
| D06 | Proposed | Acoustic first. Stage Drums, Electric Keys and Bellows experiments next. Reorder based on evidence and available owners. |
| D07 | Proposed | Keep new families sample-free, including rooms. Use measured coefficients only. Owner may separately authorize cleared feed-forward impulse responses. |
| D08 | Proposed | Waveguide first for Acoustic. Require independent coupling evidence before enabling another solver. |
| D09 | Proposed | One new class per family initially. Defer additional classes until incompatible routing or performance needs justify them. |
| D10 | Proposed | Use the resource budgets and listening protocol in [validation](validation.md). Confirm the reference machine in A0. |
| D11 | Proposed | Confirm the new CLAP namespace before A0c freeze. The existing wingfret prefix differs from the repository account. Keep both F00 IDs unchanged. |
| D12 | Proposed | Confirm [model-specific capture sources](validation.md), the two uke scales and the [agent split](review.md) before committing to release scope. |
| D13 | Proposed | Permit temporary read-only electric DSP reuse through the steel scan, then gated extraction under A0d. |
| D14 | Proposed | Cancel an unplayed partner on damping release without sustain in direct mode. Complete ringing pairs and triggered strokes. Explicit choke always cancels. Review short-note feel with players. |
| D15 | Owner confirmed | The owner made the repository public on 2026-12-22. Keep third-party instrument, maker and plugin names out of tracked content. Keep capture identities and settings local. |

## Research decisions

| ID | Evidence needed | If the evidence fails |
|---|---|---|
| R1a | A1 energy and pitch sweeps, published body data and owner blind comparison through one mic | Revise coupling and keep Acoustic experimental |
| R1b | Authorized model-specific measurements and an independent validation split | Defer fitting for affected models |
| R2 | A4 paired solver cost and twelve-string listening tests | Retain six-string preview and defer paired release |
| R3 | Drums plate CPU and blind metallic tail comparison | Ship no cymbal claim until a reduced model passes |
| R4 | Bellows pressure, bow friction and wind register sweeps | Evaluate each separately, narrow operating range or defer |
| R5 | Large piano and harp bank scaling under sustain | Bound active modes and recheck audible truncation |
| R6 | Player review of regional techniques and vowel recognition | Keep the affected model in research |

Record the build, fixtures, measured result, independent reviewer and go, revise or
defer recommendation on the relevant PR. Link the decision here when resolved.
