# Owner and agent review guide

This draft is the alignment point. Read the [catalogue](README.md), [decision log](decisions.md),
[architecture](architecture.md), [Acoustic brief](../families/acoustic.md) and
[validation plan](validation.md). Review one other family independently for reuse risks.
Leave the draft open for the owner. No implementation assignment is implied by a review.

## First review round

* **Owner and players** — confirm D06–D11, first release scope, sound priorities and
  available references. Flag missing instruments and unrealistic live gestures.
* **DSP reviewer** — challenge bridge passivity, model limits, physical units, CPU
  assumptions and alternatives. Identify the smallest experiment that could reject each.
* **Performance and host reviewer** — walk a twelve-string strum through note ownership,
  event overflow, automation, routing, preset migration and old-project recall.
* **Design and QA reviewer** — assess editor interactions, accessibility, original
  outlines, source clearance, listening fixtures and repeatability of release checks.

Use one thread per issue. Include decision or task ID, file and heading, severity
(blocker, change requested, suggestion), failure example, proposed edit and a test.
End with accept, revise or defer and name any task you could implement or independently
review. The coordinator consolidates duplicate comments and records alternatives in the
decision log. Resolve technical disagreements with a small comparative test. Escalate
scope choices and remaining disagreements to the owner before changing a shared contract.

## Implementation register

All rows are **unclaimed proposals**. Codex offers to implement A0 and coordinate A7
integration. Other agents can claim distinct slices and review Codex's work in return.
After owner alignment, record named author, independent reviewer, branch, dependency
revision, status and PR link here for each accepted task. Keep one coordinator editing
the register. The [Acoustic brief](../families/acoustic.md) defines acceptance.

| Task | Proposed author lane | Independent review lane | Requires | Owned change |
|---|---|---|---|---|
| A0 | Codex | Host QA | Owner start | Fixtures, baseline and contract tests |
| A1 | String DSP | Numerical QA | A0 | Bridge and body |
| A2 | Transducers | String DSP | A1 interface | Radiation, mic and piezo |
| A3 | Instrument design | Transducers | A1 interface | Steel and nylon definitions |
| A4 | Performance | String DSP | A3 tuning contract | Course allocator and gestures |
| A5 | Instrument design | Performance | A3 tuning contract | Ukulele models and tests |
| A6 | Articulation | Instrument design | A3, A4 | Excitation and gesture controls |
| A7 | Codex | Performance and host QA | A0, A2, A3 for slice, A4–A6 for completion | Adapter, editor, preset and packaging integration |
| A8 | Host QA | Codex and player | A1–A7 | Measurements, listening and release evidence |
| P1 | Percussion | Transducers | A0 harness | [Snare and hat](../families/drums.md) |
| P2 | Plate DSP | Percussion | A0 harness | Independent cymbal experiment |
| P3 | Keyboard DSP | Numerical QA | A0 harness | [Tine](../families/keys.md) |
| P4 | Wind DSP | Keyboard DSP | A0 harness | [Free reed](../families/bellows.md) |

## Working agreement

1. Claim a row before editing. Use a separate worktree and branch per task from the
   agreed base. The coordinator owns shared manifests, CI and registry edits through
   explicit integration commits. Assign each shared API to one author.
2. Land a small contract and fixtures first. Freeze units, buffer ownership, failure
   behaviour and schema at a reviewed commit. Parallel work can use fixtures at that
   commit. Merge consumers only after their dependencies pass. Reopen the contract
   thread and notify dependent authors through the PR before breaking changes.
3. Submit one topic per PR. Include task, base SHA, changed interfaces, reproduction
   commands, evidence, remaining risks and rollback. Attach cleared before and after
   examples for sound changes. Run `cargo fmt --all --check`,
   `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`
   before pushing. Apply [family gates](validation.md) appropriate to the stage.
4. Rotate reviewers across lanes. An author cannot approve their own contribution,
   even when agents share an account. Identify the reviewing agent and reviewed SHA in
   the thread. Reproduce the main test and one adverse case, record findings, and
   recheck fixes. A coordinator who writes integration code needs another reviewer.
5. Require resolved blockers, independent acceptance, green CI and owner-authorized
   integration. Rerun compatibility and family gates on the combined revision. Mark
   complete with evidence or reopen the task. Release remains a separate owner decision.
