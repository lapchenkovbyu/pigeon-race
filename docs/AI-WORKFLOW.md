# How this was built with AI agents

Plainly: the hands-on work was done by AI agents. The owner (the applicant) set the
direction in a written brief: stack (Rust + Laravel Rust + PostgreSQL, from his own
benchmark), docs in English, one PR per feature with merge commits, a real 4-hour timebox,
correctness before features, and the list of traps to get right. An orchestrating agent
(Claude, acting as tech lead) then planned, wrote most of the code, delegated parts to
subagents, reviewed their output, and merged. The owner did not edit code during the timebox.

## Roles

| Agent | Model | Did what | How its output was checked |
| --- | --- | --- | --- |
| Orchestrator ("tech lead") | Claude Opus | Read the brief and the framework's docs/source, planned the PRs, wrote the app, the result rules and their tests, the scenario with hand-computed answers, the docs; ran every build and test; opened and merged PRs | Tests, the simulator, the verify script, the reviewer below |
| Simulator author | Claude Sonnet | Wrote `simulator/` from the protocol and the rule list only, in parallel with the app (it never saw the Rust code) | Its offline `--selftest`; then live against the app: every race `MATCH` |
| Correctness reviewer | Claude Opus | Read-only review of PRs #2-#3 with only the task text and the code, asked for concrete event sequences that break the API | Each finding reproduced as a failing test first, then fixed in PR #6 |
| Research helper | Claude Haiku | Extracted the benchmark numbers from the owner's benchmark PDF for `DECISIONS.md` | Spot-checked against the PDF page |

Model tiering: the smallest model that should succeed (Haiku for extraction, Sonnet for a
well-specified independent component, Opus for the core rules and the adversarial review).

## Practices that mattered

- **Independent implementations.** The simulator computes the expected answer itself, from
  the rules, without seeing the app. Two implementations agreeing over many random faulty
  races is stronger evidence than one implementation's own tests. Its first live run found a
  real bug (production mode rejected the `app:8080` Host header, PR #4).
- **Review by a fresh agent, given the code, not the author's conclusions.** It found no wrong
  answer in the core but found input-parsing gaps and one rule ambiguity (PR #6).
- **Tests first for fixes.** Every review finding became a failing test before the fix.
- **Hand-computed oracle.** `tests/fixtures/scenario.json` and its README table were computed
  by hand, used by both `cargo test` and `scripts/verify.sh`.
- **Facts over memory.** The framework is a 0.3 beta, newer than any model's training data,
  so the agent read its bundled docs and source (`docs/*.md` in the crate) before writing code.

## Instructions for agents in this repo

`AGENTS.md` (and `CLAUDE.md`, which points to it): layout, the rule that every result rule
needs a unit test and a line in `ASSUMPTIONS.md`, and the PR workflow.

## What did not go perfectly

- A cargo test for "production accepts any Host" could not be written: the framework's test
  harness refuses `APP_ENV=production`. Covered end-to-end by the simulator and verify script.
- arm64 was not built locally (needs QEMU binfmt on a shared machine); see `DECISIONS.md` #7.
