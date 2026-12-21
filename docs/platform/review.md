# Owner and agent review guide

This draft is the alignment point. Read the [catalogue](README.md), [decision log](decisions.md),
[architecture](architecture.md), [Acoustic brief](../families/acoustic.md) and
[validation plan](validation.md). Review one other family independently for reuse risks.
Leave the draft open for the owner. No implementation assignment is implied by a review.

## Review criteria

* **Owner and players** — confirm D06–D14, first release scope, sound priorities and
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

Round two proposal following [Gemini](https://github.com/tuturu742/wingfret-instruments/pull/67#pullrequestreview-6436079222),
[Claude](https://github.com/tuturu742/wingfret-instruments/pull/67#pullrequestreview-6436083930),
[the reconciliation](https://github.com/tuturu742/wingfret-instruments/pull/67#issuecomment-7904417117)
and [OpenCode](https://github.com/tuturu742/wingfret-instruments/pull/67#pullrequestreview-6436262894).
GLM means OpenCode and Gemini means Antigravity. The rows below reflect the second review.
Reversible design and local contract trials can proceed while the draft is open. Start implementation from merged
main after owner approval. Codex records status, branch, dependency SHA, PR and acceptance
link for each claim here. Scope and gates live in the [Acoustic brief](../families/acoustic.md).

| Task | Author | Reviewer | Start after | Owned deliverable |
|---|---|---|---|---|
| A0a | Codex | GLM | Owner start | F00 fixtures, measurement library and CPU baseline |
| A0b | Codex | Gemini + Claude | Owner start | Headless harness, course, bridge, event and control contracts |
| A0c | Codex | GLM | Owner start | Data-only identity registry, packaging and portability checks |
| A1 | Gemini | Claude | A0b | String voices, passive bridge, energy accounting and resonance sweep |
| A3 | GLM | Claude | A0b | Steel and nylon data first, integration tests after A1 |
| A4 | Claude | GLM | A0b | Course solver and event ownership on synthetic data |
| A7a | Codex | GLM (proposed) | A0b + A0c | Adapter scaffold, CI matrix and layout fixtures |
| A2 | Gemini | GLM | A1 | Mic and piezo, feed-forward radiation |
| A4b | Claude | Codex | A0b for FakeBank, A1–A4 for integration | Headless engine, `wingfret-acoustic-cli` and R1a listening render |
| A7b | Codex | Gemini | A4b, A7a and R1a | Playable steel slice, host scan and recall |
| A5 | GLM | Claude | A3 + A4 | Ukulele models and allocation tests, accept after R1a |
| A6 | Claude | GLM | A1 + A3 + A4 | Gestures, taps and knocks, accept after R1a |
| A7c | Codex | Gemini | A5 + A6 + A7b + A0d | Complete editor, presets and bundle matrix |
| A0d | Codex | Claude | A0a + A7b | Isolate reused DSP in gated follow-ups |
| A8a | Gemini | Claude | A7c + A0a + R1b | Fit body and string response, optimize |
| A8b | GLM | Codex + owner | A8a | Independent validation run and blinded listening pack |
| P3 | Codex | Gemini | A7b | [Tine and pickup](../families/keys.md) |
| P2 | Gemini | Claude | A7b + A2 | [Nonlinear plate](../families/drums.md) |
| P4 | Claude | Codex | A7b + A6 | [Free reed](../families/bellows.md) |
| P1 | GLM | Gemini | A8b | [Snare and hat](../families/drums.md) |

Prioritize A0b. A0a and A0c can land independently. A0b supplies standalone fixtures
so the first three authors can work while Codex finishes A0c and starts A7a. Claude
tests the A1 interface with an independent reader before accepting it. GLM runs A8b
without fitting or judging GLM's definitions. Codex verifies measurements and the owner
judges the sound. Defer prototypes until the steel scan and prefer P3 first.

## Round two review

* Gemini — check the bridge energy budget, A2 timing and A7 isolation.
* Claude — challenge the temporary dependency, course lifecycle and R1 listening gate.
* GLM — check two-stage calibration, fixture repeatability and the A0a/A8b split.
* Owner — confirm D07, D11 and D12 in the [decision log](decisions.md), especially
  the reference source and permission to proceed after the draft is aligned.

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

Read [AGENTS.md](../../AGENTS.md) in full before claiming a row. Codex owns root
manifests, bundler, lockfile, CI and this register. Use a separate `CARGO_TARGET_DIR`
per agent across that agent's worktrees. Never modify a peer's checkout, force-push
a shared branch or touch a running Spinus session. Take the same exclusive lock for
benchmarks and full release builds across all worktrees, for example

```sh
flock "$(git rev-parse --path-format=absolute --git-common-dir)/bench.lock" cargo build --workspace --release
```

Under the shared GitHub account, record `ACCEPT <task> @ <full SHA> — <agent>`
with commands, outcomes and adverse case. Acceptance applies to that revision only.
A new push requires rechecking affected evidence. This convention supplements host
branch protection. The coordinator links each acceptance before integration.
