# Pigeon race

Race results service for a pigeon club. Loft timers post events (arrivals, power cuts, clock
checks), the club posts races, owners post ring replacements; the service returns each race's
results by speed. It is built for the failure cases the task lists: retries, any order,
batches hours late, wrong clocks after a power cut, replaced rings.

Task (Ukrainian original): [docs/TASK.md](docs/TASK.md).
Stack: Rust + [Laravel Rust](https://github.com/laravel/rust-framework) 0.3, PostgreSQL 17,
a Python timer simulator. Why: [DECISIONS.md](DECISIONS.md). Rules and judgment calls:
[ASSUMPTIONS.md](ASSUMPTIONS.md). How AI agents built it: [docs/AI-WORKFLOW.md](docs/AI-WORKFLOW.md).

## Run it

Needs Docker with Compose v2, on amd64 or arm64 (CI runs the stack on both). `make` is
only a shortcut; every target's plain command is shown below. `scripts/verify.sh` also needs
bash and curl (on Windows: Git Bash or WSL).

```sh
docker compose up -d --build     # or: make up      (first build compiles Rust: a few minutes)
curl localhost:8080/health       # {"status":"ok","database":true}
docker compose logs -f simulator # simulated races, each line ends MATCH or MISMATCH
docker compose down              # or: make down    (data stays in the pgdata volume)
```

Services: `app` (port 8080 on the host, `APP_PORT=9090` to change), `db` (PostgreSQL, not
published on the host), `simulator` (posts a new faulty race every few seconds forever and
checks the app's answer against its own).

## Verify and test

```sh
make verify   # = ./scripts/verify.sh: compose up, post the failure scenario in phases,
              #   compare with hand-computed answers, compose down + up, check data survived
make test     # = docker compose --profile test run --rm test
              #   cargo test in the Rust image against the compose PostgreSQL (first run
              #   compiles for a few minutes; each test gets its own migrated database)
```

`make test` runs 44 tests: 29 unit tests (every result and audit rule, `src/results.rs`,
`src/audit.rs`) and 15 HTTP integration tests (`tests/`). The scenario and its hand-computed
answers: [tests/fixtures/README.md](tests/fixtures/README.md). Expected `make verify` output:

```text
  PASS  phase 1: every event (with retries, shuffled) answers 2xx
  PASS  phase 1: no made-up speeds before the clock_check and ring_replaced arrive
  PASS  phase 2: late clock_check and ring_replaced answer 2xx
  PASS  phase 2: late events correct the results (hand-computed answer)
  PASS  retry storm: every event again answers 200 duplicate
  PASS  retry storm: results unchanged
  PASS  malformed event answers 422
  PASS  same timer_id+seq with different content answers 409
  PASS  unknown race answers 404
  PASS  data survived restart: results unchanged
==> verify OK
```

`verify.sh` restarts the stack (down + up) for the persistence check; data is kept. GitHub
Actions runs `cargo test` and `verify.sh` on every PR, on amd64 and arm64 runners.

## API

`POST /events`, one JSON event per request:

```sh
curl -X POST localhost:8080/events -H 'content-type: application/json' -d '{"type":"race","race_id":"R1","release_at":"2026-06-01T07:00:00Z","entries":[{"ring":"UA-26-0001","loft_id":"L1"}],"distances_m":{"L1":60000}}'
curl -X POST localhost:8080/events -H 'content-type: application/json' -d '{"type":"arrival","timer_id":"T1","seq":1,"race_id":"R1","ring":"UA-26-0001","clock":"2026-06-01T07:50:00Z"}'
curl localhost:8080/races/R1/results
# [{"ring":"UA-26-0001","speed_m_per_min":1200.0}]
```

| Answer | Meaning |
| --- | --- |
| `201 {"status":"stored"}` | new event stored |
| `200 {"status":"duplicate"}` | identical resend, nothing changed |
| `409 {"error":...}` | same `timer_id`+`seq` (or `race_id`) with different content; first version kept |
| `422 {"error":...}` | malformed event, nothing stored |

`GET /races/{race_id}/results` returns entered birds that arrived, fastest first, speed in
m/min rounded half up to 2 decimals; `404` for an unknown race. A bird whose first arrival
cannot be timed yet (power cut, no clock check yet) is left out until it can.

`GET /races/{race_id}/report` explains the answer: the same results plus `withheld` birds with
the reason (for example `arrival on timer T-L2 seq 12 follows a power_on with no clock_check yet`)
and `not_arrived` birds.

`GET /races/{race_id}/timers` settles one of the club's disputes, *whose loft cheats with
time*: for each timer that recorded the race, the lofts it served and clock integrity
findings (clock off before any power cut, clock set without a power cut, clock going
backwards, power cut never checked, missing seq numbers). Advisory; results are not changed.
Rules: [ASSUMPTIONS.md](ASSUMPTIONS.md) #15-17.

## Code map

| Path | What |
| --- | --- |
| `src/results.rs` | All result rules as one pure function, with unit tests. Start here. |
| `src/http/handlers/events.rs` | POST /events: parse, validate, store idempotently |
| `src/http/handlers/races.rs` | GET results: load facts, call `results::compute` |
| `database/migrations/` | Raw-fact tables |
| `tests/` | Integration tests through HTTP + the failure scenario fixture |
| `simulator/simulator.py` | Fault-injecting timer simulator with its own expected answers |
| `scripts/verify.sh`, `scripts/verify.py` | End-to-end check |
| `AGENTS.md`, `CLAUDE.md` | Instructions for AI agents working in this repo |

## Timebox

- Start: 2026-12-14T09:30:19Z (first commit)
- Hard stop: 2026-12-14T13:30:19Z
- Work stopped: 2026-12-14T12:25:15Z, inside the timebox (this commit is the last one).
- One branch and one PR per feature, merged with merge commits; history as it happened.

Evidence at the stop:
- `make test`: 44 passed on a fresh clone; CI green on amd64 and arm64 (`cargo test` + `verify.sh`).
- `verify.sh` on a fresh clone: 10/10 PASS, including `docker compose down` + `up` persistence.
- Simulator, about 2 hours with a 10 ms event delay: 5374 faulty races, 5374 `MATCH`, 0 `MISMATCH`.

## Not done / next steps

Core protocol, tests, simulator, verify script, docs and one extra dispute are done. Not done,
in the order we would do it next:

1. **Race corrections.** A changed `race` answers 409 and the first version stays. Next: accept
   the latest version until `release_at` (needs the club's process; `ASSUMPTIONS.md`).
2. **Timer-to-loft binding.** The protocol has none, so an arrival on another loft's timer
   counts. Next: register timers per loft and flag (not count) foreign arrivals.
3. **Authentication of senders.** Anyone who can reach port 8080 can post events. Next: a
   token per timer and for the club, checked in a middleware.
4. **Simulator does not inject cheating timers**, so the `/timers` audit is covered only by
   unit and integration tests, not by the long-running simulation.
5. **Scale.** Results are computed on every read from the involved timers' full history
   (milliseconds at club scale). For a federation: a per-race projection rebuilt on relevant
   events, with `results::compute` kept as the single source of truth.
6. **Other disputes** (most reliable bird, weather) and any UI: deliberately left out.
7. **Missing `power_on` detection.** A gap in `seq` is reported by the audit but does not hold
   back results.
