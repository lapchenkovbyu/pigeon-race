#!/usr/bin/env python3
"""Timer simulator for the pigeon-race results service (stdlib only).

Waits for GET /health, then loops simulated races forever. Each race posts
events to POST /events (with injected faults), computes the expected ranking
itself from the true (uncorrupted) times, then GETs /races/{id}/results and
logs "race <id>: MATCH (n birds)" or "MISMATCH: <diff>".

A random run id (6 hex chars) goes into timer, loft, ring and race ids, so a
restart never collides with data stored earlier. Timers (and their seq
counters and clock errors) persist across the races of one run; each race
uses new lofts. Simulated dates advance one day per race; sending is real time.

Faults (random per race, listed in the log): duplicates, shuffled order, a
silent timer sending its batch late, power cut (power_on + wrong clock +
clock_check, possibly after the arrivals), arrivals before release, repeat
arrivals, birds not in entries, ring replacement (ring_replaced sent before,
after or never; chains of 2), race event sent after some arrivals.

Env: APP_URL (http://app:8080), SIM_EVENT_DELAY_MS (150), SIM_RACE_PAUSE_S (15),
SIM_SEED (optional; also fixes the run id, so reuse it only on a fresh DB),
SIM_RACES (0 = forever). `--selftest` generates races offline and checks them.
"""
from __future__ import annotations

import http.client
import json
import os
import random
import sys
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from datetime import datetime, timezone
from decimal import Decimal

APP_URL = os.environ.get("APP_URL", "http://app:8080").rstrip("/")
EVENT_DELAY = float(os.environ.get("SIM_EVENT_DELAY_MS", "150")) / 1000
RACE_PAUSE = float(os.environ.get("SIM_RACE_PAUSE_S", "15"))
SEED = os.environ.get("SIM_SEED")
MAX_RACES = int(os.environ.get("SIM_RACES", "0"))

FMT = "%Y-%m-%dT%H:%M:%SZ"
CLOCK_RESET = 946684800  # 2000-01-01T00:00:00Z, what a timer shows after a power cut
DAY = 86400
FAULT_P = {"dup": .5, "shuffle": .5, "silent": .3, "cut": .5, "prerelease": .4,
           "repeat": .5, "nonentry": .4, "replace": .5, "racelate": .3}


def iso(t: int) -> str:
    return datetime.fromtimestamp(t, timezone.utc).strftime(FMT)


def from_iso(s: str) -> int:
    return int(datetime.strptime(s, FMT).replace(tzinfo=timezone.utc).timestamp())


def log(msg: str) -> None:
    print(f"{time.strftime('%H:%M:%S')} {msg}", flush=True)


# ---------------------------------------------------------------- model

@dataclass
class Timer:
    id: str
    seq: int = 0
    shift: int = 0  # clock - true time, seconds; changes at each power cut


@dataclass
class Bird:
    ring: str        # ring in entries
    loft: str
    flight: int      # true flight time, seconds
    arrives: bool
    wire_ring: str = ""  # ring the timer sees (differs after replacement)


@dataclass
class Race:
    id: str
    release: int
    entries: list[dict]
    dist: dict[str, int]
    arrivals: list[tuple[int, str]]  # (true time, ring on the wire), all timers
    links: list[tuple[str, str]]     # ring_replaced events that are actually sent
    order: list[dict]                # events in send order, duplicates included
    faults: list[str] = field(default_factory=list)
    expected: list[tuple[str, Decimal]] = field(default_factory=list)


# ---------------------------------------------------------------- expected result

def expected_results(release: int, entries: list[dict], dist: dict[str, int],
                     arrivals: list[tuple[int, str]],
                     links: list[tuple[str, str]]) -> list[tuple[str, Decimal]]:
    """Rules 2-4: first arrival after release, ring chains, half-up 2 decimals."""
    nxt = dict(links)
    out = []
    for e in entries:
        valid, r = {e["ring"]}, e["ring"]
        while r in nxt and nxt[r] not in valid:
            r = nxt[r]
            valid.add(r)
        times = [t for t, ring in arrivals if ring in valid and t > release]
        if not times:
            continue
        flight = min(times) - release
        hundredths = (2 * dist[e["loft_id"]] * 6000 + flight) // (2 * flight)  # half-up
        out.append((e["ring"], Decimal(hundredths) / 100))
    out.sort(key=lambda x: (-x[1], x[0]))
    return out


def replay(events: list[dict], race_id: str) -> list[tuple[str, Decimal]]:
    """Selftest only: rebuild the result from wire events (dedupe by seq, clock offsets)."""
    seen, by_timer, race, links = set(), {}, None, []
    for e in events:
        if e["type"] == "race" and e["race_id"] == race_id:
            race = e
        elif e["type"] == "ring_replaced":
            links.append((e["old_ring"], e["new_ring"]))
        elif "timer_id" in e and (e["timer_id"], e["seq"]) not in seen:
            seen.add((e["timer_id"], e["seq"]))
            by_timer.setdefault(e["timer_id"], []).append(e)
    arrivals = []
    for evs in by_timer.values():
        segs: list[list[dict]] = [[]]
        for e in sorted(evs, key=lambda e: e["seq"]):
            if e["type"] == "power_on":
                segs.append([])
            segs[-1].append(e)
        for i, seg in enumerate(segs):
            off: int | None = 0
            if i > 0:
                chk = next((e for e in seg if e["type"] == "clock_check"), None)
                off = from_iso(chk["true_time"]) - from_iso(chk["clock"]) if chk else None
            if off is None:
                continue
            arrivals += [(from_iso(e["clock"]) + off, e["ring"]) for e in seg
                         if e["type"] == "arrival" and e["race_id"] == race_id]
    assert race is not None, "race event missing"
    release = from_iso(race["release_at"])
    return expected_results(release, race["entries"], race["distances_m"], arrivals, links)


# ---------------------------------------------------------------- race generation

def chance(rng: random.Random, p: float) -> bool:
    return rng.random() < p


def make_birds(rng: random.Random, run: str, n: int, lofts: list[tuple[str, int]]) -> list[Bird]:
    birds, k = [], 0
    for loft_id, dist in lofts:
        for _ in range(rng.randint(2, 5)):
            k += 1
            speed = rng.uniform(900, 1600)
            birds.append(Bird(f"UA-{run}-{n:03d}-{k:03d}", loft_id,
                              round(dist * 60 / speed), rng.random() > 0.1))
    for b in birds:
        b.wire_ring = b.ring
    return birds


def make_replacements(rng, birds: list[Bird]) -> tuple[list[dict], list[dict], list[dict], list[str]]:
    """Returns (links sent before, links sent after, links never sent, notes); updates wire_ring."""
    before, after, never, notes = [], [], [], []
    for b in rng.sample([b for b in birds if b.arrives], k=min(2, sum(b.arrives for b in birds))):
        chain = [b.ring] + [f"{b.ring}{s}" for s in "BC"[:rng.choice([1, 1, 2])]]
        b.wire_ring = chain[-1]
        for old, new in zip(chain, chain[1:]):
            mode = rng.choices(["before", "after", "never"], [.4, .4, .2])[0]
            ev = {"type": "ring_replaced", "old_ring": old, "new_ring": new}
            {"before": before, "after": after, "never": never}[mode].append(ev)
            notes.append(f"{old[-8:]}->{new[-9:]}:{mode}")
    return before, after, never, notes


def make_race(rng: random.Random, run: str, n: int, timers: list[Timer]) -> Race:
    rid = f"R{run}-{n:03d}"
    day = from_iso("2026-06-01T00:00:00Z") + (n - 1) * DAY
    release = day + rng.randrange(6 * 3600, 10 * 3600)
    f = {k: chance(rng, p) for k, p in FAULT_P.items()}
    faults: list[str] = []
    nl = rng.randint(3, 6)
    lofts = [(f"L{run}-{n:03d}-{i}", rng.randint(40_000, 300_000)) for i in range(nl)]
    timer_of = {loft: timers[i] for i, (loft, _) in enumerate(lofts)}
    birds = make_birds(rng, run, n, lofts)
    entries = [{"ring": b.ring, "loft_id": b.loft} for b in birds]
    race_ev = {"type": "race", "race_id": rid, "release_at": iso(release), "entries": entries,
               "distances_m": {loft: d for loft, d in lofts}}

    before = after = never = []
    if f["replace"]:
        before, after, never, notes = make_replacements(rng, birds)
        faults.append("ring-replaced[" + ",".join(notes) + "]")

    # raw[timer.id] = [(true_time, order, kind, ring)]
    raw: dict[str, list[tuple[int, int, str, str]]] = {t.id: [] for t in timers}
    arrivals: list[tuple[int, str]] = []

    def add_arrival(timer: Timer, t: int, ring: str) -> None:
        raw[timer.id].append((t, 1, "arrival", ring))
        arrivals.append((t, ring))

    for b in birds:
        if b.arrives:
            add_arrival(timer_of[b.loft], release + b.flight, b.wire_ring)
    first_arrivals = {tid: [t for t, *_ in rs] for tid, rs in raw.items()}
    if f["prerelease"]:
        picks = rng.sample(birds, k=min(rng.randint(1, 2), len(birds)))
        for b in picks:
            add_arrival(timer_of[b.loft], release - rng.randint(30, 900), b.wire_ring)
        faults.append(f"pre-release({len(picks)})")
    if f["repeat"]:
        reps = [b for b in birds if b.arrives and chance(rng, .4)]
        for b in reps:
            tm = timer_of[b.loft] if chance(rng, .7) else rng.choice(timers[:nl])
            add_arrival(tm, release + b.flight + rng.randint(60, 3600), b.wire_ring)
        faults.append(f"repeat({len(reps)})")
    if f["nonentry"]:
        m = rng.randint(1, 3)
        for j in range(m):
            add_arrival(rng.choice(timers[:nl]), release + rng.randint(1500, 20000),
                        f"UA-{run}-{n:03d}-X{j}")
        faults.append(f"non-entry({m})")
    if f["cut"]:
        cand = [t for t in timers[:nl] if first_arrivals[t.id]]
        for tm in rng.sample(cand, k=min(len(cand), rng.choice([1, 1, 2]))):
            last = max(first_arrivals[tm.id])
            used = {t for t, *_ in raw[tm.id]}
            tc = rng.randint(release + 60, last - 1)
            while tc in used:
                tc = rng.randint(release + 60, last - 1)
            late_check = chance(rng, .5)
            tchk = last + rng.randint(30, 600) if late_check else tc + rng.randint(30, 900)
            while tchk in used or tchk == tc:
                tchk += 1
            raw[tm.id] += [(tc, 0, "power_on", ""), (tchk, 1, "clock_check", "")]
            faults.append(f"power-cut({tm.id[-2:]},check {'after' if late_check else 'amid'} arrivals)")

    # assign seq in true-time order, derive the (possibly wrong) clock
    wire: dict[str, list[tuple[int, dict]]] = {}
    for tm in timers:
        wire[tm.id] = []
        for t, _, kind, ring in sorted(raw[tm.id], key=lambda x: (x[0], x[1])):
            tm.seq += 1
            if kind == "power_on":
                tm.shift = CLOCK_RESET - t
            ev = {"type": kind, "timer_id": tm.id, "seq": tm.seq, "clock": iso(t + tm.shift)}
            if kind == "arrival":
                ev.update(race_id=rid, ring=ring)
            elif kind == "clock_check":
                ev["true_time"] = iso(t)
            wire[tm.id].append((t, ev))

    silent = rng.choice(timers[:nl]).id if f["silent"] and nl else None
    if silent:
        faults.append(f"silent-timer({silent[-2:]})")
    body = [e for _, e in sorted([x for tid, evs in wire.items() if tid != silent for x in evs],
                                 key=lambda x: x[0])]
    late = [e for _, e in wire.get(silent, [])] if silent else []
    if f["shuffle"]:
        rng.shuffle(body)
        rng.shuffle(late)
        faults.append("shuffled")
    head = list(before)
    if f["racelate"] and body:
        k = rng.randint(1, max(1, len(body) // 2))
        body.insert(k, race_ev)
        faults.append(f"race-late(after {k} events)")
    else:
        head.append(race_ev)
    order = head + body + late + after

    if f["dup"]:
        keyed, extra = [(float(i), e) for i, e in enumerate(order)], 0
        for i, e in enumerate(order):
            if chance(rng, .3):
                for _ in range(rng.randint(1, 2)):
                    keyed.append((i + rng.uniform(0, 8), e))
                    extra += 1
        keyed.sort(key=lambda x: x[0])
        order = [e for _, e in keyed]
        faults.append(f"duplicates({extra})")

    sent_links = [(e["old_ring"], e["new_ring"]) for e in before + after]
    race = Race(rid, release, entries, race_ev["distances_m"], arrivals, sent_links, order, faults)
    race.expected = expected_results(release, entries, race.dist, arrivals, sent_links)
    return race


# ---------------------------------------------------------------- HTTP

def http_call(method: str, path: str, body: dict | None = None, timeout: float = 10) -> tuple[int, str]:
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(APP_URL + path, data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.read().decode(errors="replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(errors="replace")


def wait_health() -> None:
    log(f"waiting for {APP_URL}/health")
    while True:
        try:
            if http_call("GET", "/health", timeout=3)[0] == 200:
                log("app is healthy")
                return
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(2)


def send_event(ev: dict) -> bool:
    """POST with backoff on network errors/5xx. Any 2xx is accepted; 4xx is logged, not retried."""
    delay = 0.5
    for _ in range(8):
        try:
            status, body = http_call("POST", "/events", ev)
        except (OSError, http.client.HTTPException) as e:
            status, body = 0, str(e)
        if 200 <= status < 300:
            return True
        if 400 <= status < 500:
            log(f"  rejected {status}: {ev['type']} {ev.get('timer_id', '')}/{ev.get('seq', '')}: {body[:150]}")
            return False
        time.sleep(delay)
        delay = min(delay * 2, 5)
    log(f"  gave up on {ev['type']} {ev.get('timer_id', '')}/{ev.get('seq', '')}")
    return False


# ---------------------------------------------------------------- verification

def diff(want: list[tuple[str, Decimal]], got: list[tuple[str, Decimal]]) -> str:
    w, g = dict(want), dict(got)
    parts = []
    if len(g) != len(got):
        parts.append("duplicate rings in response")
    if miss := [r for r in w if r not in g]:
        parts.append(f"missing {miss[:5]}")
    if extra := [r for r in g if r not in w]:
        parts.append(f"unexpected {extra[:5]}")
    if wrong := [f"{r[-8:]} want {w[r]} got {g[r]}" for r in w if r in g and w[r] != g[r]]:
        parts.append("speed " + "; ".join(wrong[:4]))
    if not parts and [r for r, _ in want] != [r for r, _ in got]:
        parts.append("order differs")
    return ", ".join(parts)


def fetch_results(race_id: str) -> tuple[list[tuple[str, Decimal]] | None, str]:
    try:
        status, body = http_call("GET", f"/races/{race_id}/results")
    except (OSError, http.client.HTTPException) as e:
        return None, f"GET failed: {e}"
    if status != 200:
        return None, f"GET {status}: {body[:100]}"
    try:
        rows = json.loads(body, parse_float=Decimal)
        return [(x["ring"], Decimal(x["speed_m_per_min"])) for x in rows], ""
    except (ValueError, KeyError, TypeError) as e:
        return None, f"bad body ({e}): {body[:100]}"


def check_race(race: Race, failed: int) -> None:
    problem = ""
    for attempt in range(5):
        got, problem = fetch_results(race.id)
        if got is not None:
            problem = diff(race.expected, got)
            if not problem:
                break
        time.sleep(1)
    note = f" [{failed} events not delivered]" if failed else ""
    if problem:
        log(f"race {race.id}: MISMATCH {problem}{note}")
    else:
        log(f"race {race.id}: MATCH ({len(race.expected)} birds){note}")


# ---------------------------------------------------------------- main

def new_run(seed: str | None) -> tuple[random.Random, str, list[Timer]]:
    rng = random.Random(int(seed) if seed else None)
    run = "".join(rng.choices("0123456789abcdef", k=6))
    return rng, run, [Timer(f"T{run}-{i}") for i in range(6)]


def describe(race: Race) -> str:
    return (f"race {race.id}: lofts={len(race.dist)} entries={len(race.entries)} "
            f"events={len(race.order)} faults=[{'; '.join(race.faults) or 'none'}]")


def selftest() -> int:
    rng, run, timers = new_run(SEED or "7")
    log(f"selftest run={run}")
    sent: list[dict] = []
    bad = 0
    for n in range(1, 9):
        race = make_race(rng, run, n, timers)
        sent += race.order
        log(describe(race))
        log("  expected: " + ", ".join(f"{r[-8:]}={s}" for r, s in race.expected))
        replayed = replay(sent, race.id)
        if replayed != race.expected:
            bad += 1
            log(f"  REPLAY DIFFERS: {diff(race.expected, replayed)}")
    seqs = [(e["timer_id"], e["seq"]) for e in sent if "timer_id" in e]
    log(f"selftest {'FAILED' if bad else 'OK'} ({bad} bad races, {len(set(seqs))} unique timer events)")
    return 1 if bad else 0


def main() -> int:
    if "--selftest" in sys.argv:
        return selftest()
    rng, run, timers = new_run(SEED)
    log(f"simulator start run={run} app={APP_URL}")
    wait_health()
    n = 0
    while MAX_RACES == 0 or n < MAX_RACES:
        n += 1
        race = make_race(rng, run, n, timers)
        log(describe(race))
        failed = 0
        for ev in race.order:
            failed += not send_event(ev)
            time.sleep(EVENT_DELAY)
        check_race(race, failed)
        if MAX_RACES == 0 or n < MAX_RACES:
            time.sleep(RACE_PAUSE)
    return 0


if __name__ == "__main__":
    sys.exit(main())
