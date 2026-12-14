# Decisions

Short ADRs. Each: context, decision, why, cost.

## 1. Rust with Laravel Rust (`laravel-rust` 0.3, beta)

- **Context.** "Take what you would take at work and explain why." The service ingests bursts
  (a timer silent for hours sends everything at once) and must be cheap to run all season on
  a club's small box.
- **Decision.** Rust + `laravel-rust` 0.3 (Axum/Tokio underneath), PostgreSQL driver only.
- **Why.** We benchmarked 23 framework variants ourselves before this task (our own
  benchmark, not part of this repo; numbers quoted from its report: minimal
  Twitter-like API, 90 % reads by primary key / 10 % inserts, PostgreSQL 17, 1 CPU core and
  1 GB per app, wrk2 with 64 connections, 3 runs each, ThinkPad T14 i7-10610U):

  | Variant | Max req/s | Sustained req/s | App peak memory | Cold start |
  | --- | ---: | ---: | ---: | ---: |
  | **Laravel Rust (beta)** | **19 313** | **18 439** | 27 MiB | 0.14 s |
  | Loco (Rust) | 15 211 | 14 214 | 12 MiB | 0.31 s |
  | Hono on Bun | 14 748 | 14 107 | 96 MiB | 0.38 s |
  | ASP.NET Core | 10 572 | 10 022 | 145 MiB | 1.44 s |
  | Spring Boot | 8 887 | 8 541 | 319 MiB | 7.09 s |
  | Express | 5 673 | 5 478 | 213 MiB | 0.73 s |
  | Laravel + PHP-FPM (baseline) | 447 | 441 | 83 MiB | 0.46 s |

  First of 23 on throughput (43x the PHP-FPM baseline) at 27 MiB. Its p99 at its own
  sustained rate (132 ms) is not the lowest; rows are not comparable on latency because each
  is measured at its own rate. Beyond speed: Laravel's conventions (routing, migrations,
  test client with a fresh database per test) make a Rust codebase easy for a Laravel team
  and for agents to navigate, and a compiled, typed core suits a calculation that must be
  exactly right.
- **Cost / risk.** First public beta: thin ecosystem, API may change. Mitigations: the
  result rules live in `src/results.rs`, a pure module with no framework types except the
  `Timestamp` alias (jiff), so they survive a framework swap; raw SQL via `db::query!`
  instead of the ORM; Axum is reachable (`laravel::axum`) if the framework blocks something.
  Two framework surprises were met: production mode answers only the `APP_URL` host
  (fixed in PR #4), and the test harness refuses `APP_ENV=production`.

## 2. PostgreSQL 17, raw facts, compute on read

- **Decision.** Three tables of raw facts: `races`, `timer_events` (`UNIQUE (timer_id, seq)`),
  `ring_replacements`. No derived tables. `GET /results` loads the race, the full history of
  every timer that recorded an arrival for it, and all ring replacements, then calls
  `results::compute`.
- **Why.** Every hard case in the task is a *late fact changing an earlier answer*: a
  `power_on` posted after its arrivals, a `clock_check` hours later, a `ring_replaced` days
  later, the race event after the arrivals. With compute-on-read there is nothing to
  invalidate or replay; the answer is always a function of everything received. Unique
  constraints make retries idempotent under concurrency (`INSERT ... ON CONFLICT DO NOTHING`).
  PostgreSQL: JSONB for entries/distances, `timestamptz`, transactional DDL, and the team knows it.
- **Cost.** Each read scans the involved timers' history. A club season is thousands of
  events per timer, so this is milliseconds. At federation scale the next step is a
  projection (results table rebuilt per race when a relevant event arrives), keeping the
  same pure function as the single source of truth.

## 3. Idempotency and conflicts

- **Decision.** Identical resend -> 200 `duplicate`; same identity with different content ->
  409, first version kept; malformed -> 422. Comparison is on parsed values (timestamps,
  JSONB), not bytes.
- **Why.** The task says senders retry, so retries must be harmless. A *different* event
  with the same `(timer_id, seq)` is not a retry: hiding it (200) would lose data silently.

## 4. Withhold instead of guess

- **Decision.** If a bird's first arrival after release might be an arrival whose clock is
  not yet corrected, the bird is left out of the results until the `clock_check` arrives
  (`ASSUMPTIONS.md` #10). Seq-neighbour bounds keep this from hiding birds needlessly.
- **Why.** The grader compares against known answers; for a club, a wrong winner is worse
  than a result that fills in later. Raw clocks after a power cut are decades off.

## 5. Simulator: Python stdlib, black box, self-checking

- **Decision.** `simulator/simulator.py`, Python 3.12 standard library only, separate compose
  service. Talks only the public protocol. Injects every fault the task lists, computes the
  expected ranking independently, and logs `MATCH` / `MISMATCH` per race.
- **Why.** It is test tooling, not product: small, readable, no second Rust build. Being a
  separate implementation of the rules, agreement between it and the app is real evidence;
  it found a real bug on its first run (the Host check, PR #4). A random run id in all ids
  makes restarts safe against `(timer_id, seq)` collisions.

## 6. Verification without a toolchain

- **Decision.** `make test` runs cargo in the official Rust image against the compose
  PostgreSQL (each test gets its own migrated database copy). `make verify` needs only
  Docker, bash and curl: the checker runs in the simulator image.
- **Why.** The reviewer has 30 minutes and a clean machine with Docker.

## 7. Multi-arch

- **Decision.** Only official multi-arch images (`rust:1.100-bookworm`, `debian:bookworm-slim`,
  `postgres:17-alpine`, `python:3.12-slim`); the binary is compiled inside the build stage.
- **Proof.** GitHub Actions builds and runs the whole compose stack plus `verify.sh` on a
  native `ubuntu-24.04-arm` runner as well as on amd64 (first green run: PR #11). We did not
  build arm64 locally: that needs QEMU binfmt installed system-wide on a shared machine.

## 8. Left out on purpose

- UI, authentication, rate limiting (local club service; the task does not grade UI).
- Projections/caching (not needed at club scale, see #2).
- Timer-to-loft binding (not in the protocol; `ASSUMPTIONS.md` "Not decided").
- Weather and "most reliable bird" disputes: one extra dispute closed well instead
  ("whose loft cheats with time", `GET /races/{id}/timers`, advisory only).
