# Instructions for AI coding agents

This repo is a pigeon-race results service: timers post events, `GET /races/{race_id}/results`
returns speeds. The task text is `docs/TASK.md` (Ukrainian). Rules for results live in
`ASSUMPTIONS.md`; design choices in `DECISIONS.md`. Read both before changing behaviour.

## Layout
- `src/results.rs`: the whole result calculation as a pure function, with its unit tests. Change rules here first.
- `src/http/handlers/`: `events.rs` (POST /events: validate, store, dedupe), `races.rs` (load facts, call `results::compute`).
- `database/migrations/`: forward-only SQL migrations (raw facts only, no derived tables).
- `tests/`: integration tests through the HTTP stack against PostgreSQL.
- `simulator/`: Python (stdlib only) timer simulator; it also checks the app's answers against its own.
- `scripts/verify.sh`: end-to-end failure scenario with known answers.

## Working rules
- Correctness of POST /events and GET /races/{id}/results beats new features. Any rule change needs a unit test in `src/results.rs` and a line in `ASSUMPTIONS.md`.
- Store facts, compute on read. Never "fix" stored events; late events must be able to change results.
- Tests first for bug fixes: reproduce with a failing test, then fix.
- Run `make test` (unit + integration in Docker) and `make verify` before opening a PR.
- One branch and one PR per feature, merge commits only, no force-push, no history rewrites.
- Builds run in Docker (`rust:1.100-bookworm`); keep cargo at `-j 4` on shared machines.
- Docs and code comments in English, short and plain.
