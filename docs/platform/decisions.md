# Decision log

Use IDs in review threads. Preserve superseded entries and link their replacement and
owner decision. A proposed default can change until the owner records acceptance.

| ID | Status | Decision and consequence |
|---|---|---|
| D01 | Owner confirmed | Wingfret Instruments umbrella and GitHub rename. Keep checkout path, plugin identities, preset paths and session compatibility. |
| D02 | Owner confirmed | One Rust workspace, shared libraries and separate family bundles. Preserve the existing electric pair together. |
| D03 | Owner confirmed | Linux CLAP and VST3 first. Design for portability now, Windows and macOS later. |
| D04 | Owner confirmed | One private open draft for alignment. Split implementation between agents and cross-review each contribution. |
| D05 | Owner requested | Acoustic covers steel and nylon six-strings, twelve-string and ukulele. |
| D06 | Proposed | Acoustic first. Stage Drums, Electric Keys and Bellows experiments next. Reorder based on evidence and available owners. |
| D07 | Proposed | Physical synthesis baseline. Prefer fitted coefficients to recorded playback. Review any licensed impulse response separately for provenance and cost. |
| D08 | Proposed | Waveguide first for Acoustic. Require independent coupling evidence before enabling another solver. |
| D09 | Proposed | One new class per family initially. Defer additional classes until incompatible routing or performance needs justify them. |
| D10 | Proposed | Use the resource budgets and listening protocol in [validation](validation.md). Confirm the reference machine in A0. |
| D11 | Proposed | Treat all new names, IDs, release boundaries and task assignments as provisional until reviewed. |

## Research decisions

| ID | Evidence needed | If the evidence fails |
|---|---|---|
| R1 | A1 passive energy traces and isolated bridge measurements | Reduce coupling topology and keep Acoustic experimental |
| R2 | A4 paired solver cost and twelve-string listening tests | Retain six-string preview and defer paired release |
| R3 | Drums plate CPU and blind metallic tail comparison | Ship no cymbal claim until a reduced model passes |
| R4 | Bellows pressure, bow friction and wind register sweeps | Evaluate each separately, narrow operating range or defer |
| R5 | Large piano and harp bank scaling under sustain | Bound active modes and recheck audible truncation |
| R6 | Player review of regional techniques and vowel recognition | Keep the affected model in research |

Record the build, fixtures, measured result, independent reviewer and go, revise or
defer recommendation on the relevant PR. Link the decision here when resolved.
