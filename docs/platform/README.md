# Wingfret Instruments development programme

**Draft for owner and peer review.** Start with the [review guide and task register](review.md).
The [decision log](decisions.md) separates agreed constraints from suggestions.
The [platform design](architecture.md) and [validation plan](validation.md) apply across families.
Current product work continues on the [electric roadmap](../roadmap.md).

## Catalogue and proposed order

Each row links to a standalone brief. Only F00 exists today. The order favours a playable
Acoustic instrument first, then tests whether impact, pressure and resonance models can
carry several products. The reuse column lists candidates to compare.
A family can run its experiment before another ships. Names are working titles.

| Family | First scope | Reuse or independent start | First decision |
|---|---|---|---|
| [F00 · Electric guitars and bass](../families/electric.md) | Preserve both plugins | Existing string engine | Recall and sustain baselines |
| [F01 · Acoustic](../families/acoustic.md) | Steel and nylon, twelve-string, uke | Electric string primitives | Passive body and paired courses |
| [F02 · Drums](../families/drums.md) | Acoustic kit | Independent impact study | Snare, continuous hat and plate cost |
| [F03 · Electric Keys](../families/keys.md) | Tine, reed and tangent-driven strings | Pickup and impact response | Velocity-dependent pickup spectrum |
| [F04 · Bellows](../families/bellows.md) | Accordion and bayan | Independent pressure study | Reversal under chord load |
| [F05 · Mallets](../families/mallets.md) | Tuned percussion | Keys impact, Drums modes | Bar and resonator decay |
| [F06 · Folk](../families/folk.md) | Fretted folk strings | Acoustic courses | Membrane coupling |
| [F07 · Harps](../families/harps.md) | Harps and zithers | Acoustic bridge | Sympathetic bank scaling |
| [F08 · Woodwinds](../families/woodwinds.md) | Flutes and reeds | Independent bore study | Stable register transitions |
| [F09 · Bowed Strings](../families/bowed.md) | Orchestral strings | String propagation | Stick and slip under control |
| [F10 · Brass](../families/brass.md) | Lip-driven horns | Woodwinds bore | Playable partial selection |
| [F11 · Piano](../families/piano.md) | Grand and upright | Keys hammers, Harps bank | Three-string unison cost |
| [F12 · Organ](../families/organ.md) | Electric and pipe organs | Keys controls, wind studies | Drawbar headroom and routing |
| [F13 · Regional string studies](../families/world.md) | Regional string techniques | Acoustic, Harps and Mallets | Player-validated technique |
| [F14 · Voices](../families/voices.md) | Vowels and ensembles | Independent tract study | Intelligible sustained vowels |

## Delivery sequence

1. **Protect existing sessions.** Capture F00 compatibility fixtures and costs. Continue the
   current backlog independently. Record product IDs before any extraction.
2. **Prove one new bundle.** Build a headless six-string steel instrument, then the
   playable Linux adapter. Add nylon, courses and reentrant tuning behind tested model
   definitions. Complete the four-model acceptance suite before a family release.
3. **Test independent engines.** After the A7b steel scan, run bounded Drums, Keys and
   Bellows experiments. Promote one at a time based on listening evidence, CPU and reviewer
   availability. Share a primitive only after demonstrating a second use.
4. **Expand from evidence.** Group Mallets, Folk and Harps around proven components.
   Investigate winds and bows independently. Require the bore study before Brass and the
   coupled-bank study before full Piano. Organ may begin with electrical synthesis.
   Commission individual regional techniques with players. Keep Voices experimental.
5. **Repeat per family.** A feasibility report unlocks a playable vertical slice with a
   preset, editor and host recall. Pass [release checks](validation.md) for all advertised
   variants before distribution. A failed gate returns to a smaller experiment or deferral.
   No calendar commitments until the team has measurements.

## Platform milestones

| Stage | Deliverable | Evidence required |
|---|---|---|
| Linux first | x86_64 CLAP and VST3 per family, existing electric pair intact | Existing Linux build floor, validators, isolated Spinus session, install and rollback together with F00 |
| Portability throughout | Path handling, clocks, editor embedding and host integration confined to adapters or tools | No Linux-only dependencies in DSP, portable state fixtures, explicit feature checks for SIMD and scalar tests |
| Windows | x86_64 native bundles and user preset discovery | Native CI, fresh install, both formats in compatible hosts, path and scaling checks, cross-load Linux state |
| macOS | Apple silicon and Intel builds subject to dependency support | Native CI, bundle metadata, signing and distribution review, editor scaling, both formats and cross-load tests |

A0c should trial `cargo check` for definition, core and performance crates on
`x86_64-pc-windows-gnu` and `aarch64-apple-darwin` in Linux CI before adding
native hosts. Include a negative test using a Unix-only import.

Run `python3 scripts/check-programme.py` to repeat the CI check for local inline
file links in the platform and family documents. Each family from F00 to F14 needs
one catalogue row and a distinct brief with the same ID in its heading. The check
also exercises valid and deliberately broken fixtures. It checks single-line inline
links in Markdown files directly under `docs/platform` and `docs/families`. It skips
fenced examples and single-line code spans. It does not validate reference-style
links, external URLs, heading anchors or links in other documents.

Start native ports after the Linux packaging and identity rules survive a second family.
Treat availability of native test hosts and signing credentials as release dependencies.
Track support separately for each platform and format.
