#!/usr/bin/env python3
"""End-to-end check of the running app against the hand-computed failure scenario.

Runs inside the simulator image (Python stdlib only), called by scripts/verify.sh.
Every id in tests/fixtures/scenario.json gets a fresh suffix, so each run is a new race
on a database that may already hold data, and the late-event phase can be checked.

  verify.py run            post the scenario in phases and check every answer; prints the suffix
  verify.py check SUFFIX   only re-check the results of an earlier run (after down + up)
"""
from __future__ import annotations

import json
import os
import secrets
import sys
import urllib.error
import urllib.request
from decimal import Decimal

APP_URL = os.environ.get("APP_URL", "http://app:8080").rstrip("/")
SCENARIO = json.load(open(os.environ.get("SCENARIO", "/fixtures/scenario.json")))
ID_FIELDS = ("race_id", "timer_id", "ring", "old_ring", "new_ring")
failures: list[str] = []


def call(method: str, path: str, body: dict | None = None) -> tuple[int, object]:
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(APP_URL + path, data=data, method=method, headers={"content-type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, json.loads(resp.read() or b"null")
    except urllib.error.HTTPError as err:
        return err.code, json.loads(err.read() or b"null")


def tag(event: dict, suffix: str) -> dict:
    out = {k: (f"{v}-{suffix}" if k in ID_FIELDS else v) for k, v in event.items()}
    if out.get("type") == "race":
        out["entries"] = [{**e, "ring": f"{e['ring']}-{suffix}"} for e in event["entries"]]
    return out


def expected(suffix: str, rows: list[dict]) -> list[tuple[str, Decimal]]:
    return [(f"{r['ring']}-{suffix}", Decimal(str(r["speed_m_per_min"])).quantize(Decimal("0.01"))) for r in rows]


def check(name: str, ok: bool, detail: str = "") -> None:
    print(f"  {'PASS' if ok else 'FAIL'}  {name}" + (f"  ({detail})" if detail and not ok else ""))
    if not ok:
        failures.append(name)


def check_results(name: str, suffix: str, want: list[tuple[str, Decimal]]) -> None:
    status, body = call("GET", f"/races/{SCENARIO['race_id']}-{suffix}/results")
    got = [(r["ring"], Decimal(str(r["speed_m_per_min"]))) for r in body] if status == 200 else body
    check(name, status == 200 and got == want, f"status {status}, got {got}, want {want}")


def post_all(name: str, events: list[dict], allowed: set[int]) -> None:
    bad = [(e, s, b) for e in events for s, b in [call("POST", "/events", e)] if s not in allowed]
    check(name, not bad, f"{len(bad)} unexpected answers, first: {bad[:1]}")


def run() -> str:
    suffix = secrets.token_hex(3)
    events = [tag(e, suffix) for e in SCENARIO["events"]]
    late = [e for e in events if e["type"] in ("clock_check", "ring_replaced")]
    early = [e for e in events if e not in late]
    full = expected(suffix, SCENARIO["expected"])
    print(f"scenario {SCENARIO['race_id']}-{suffix}: {len(events)} events against {APP_URL}")

    post_all("phase 1: every event (with retries, shuffled) answers 2xx", early, {200, 201})
    timed_early = [r for r in full if r[0].split("-")[2] in ("0006", "0001", "0002")]
    check_results("phase 1: no made-up speeds before the clock_check and ring_replaced arrive", suffix, timed_early)

    post_all("phase 2: late clock_check and ring_replaced answer 2xx", late, {200, 201})
    check_results("phase 2: late events correct the results (hand-computed answer)", suffix, full)

    post_all("retry storm: every event again answers 200 duplicate", events, {200})
    check_results("retry storm: results unchanged", suffix, full)

    status, _ = call("POST", "/events", {"type": "arrival", "timer_id": f"T-L1-{suffix}", "seq": 2})
    check("malformed event answers 422", status == 422, f"status {status}")
    status, _ = call("POST", "/events", {**events[1], "clock": "2026-06-01T07:49:00Z"})
    check("same timer_id+seq with different content answers 409", status == 409, f"status {status}")
    status, _ = call("GET", f"/races/no-such-race-{suffix}/results")
    check("unknown race answers 404", status == 404, f"status {status}")
    return suffix


def main() -> int:
    if len(sys.argv) >= 3 and sys.argv[1] == "check":
        suffix = sys.argv[2]
        print(f"re-checking scenario {SCENARIO['race_id']}-{suffix}")
        check_results("data survived restart: results unchanged", suffix, expected(suffix, SCENARIO["expected"]))
    else:
        suffix = run()
        print(f"SUFFIX={suffix}")
    print("RESULT: " + ("OK" if not failures else f"FAILED ({len(failures)})"))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
