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

Needs Docker (with Compose) on amd64 or arm64. Nothing else.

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
make verify   # ./scripts/verify.sh: compose up, post the failure scenario in phases,
              # compare with hand-computed answers, compose down + up, check data survived
make test     # cargo test in the Rust image against the compose PostgreSQL:
              # unit tests for every result rule + HTTP integration tests
```

`make verify` prints one PASS/FAIL line per check. The scenario and its hand-computed
answers: [tests/fixtures/README.md](tests/fixtures/README.md).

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
- One branch and one PR per feature, merged with merge commits; history as it happened.

## Not done / next steps

Filled in at the end of the timebox.
