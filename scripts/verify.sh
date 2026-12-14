#!/usr/bin/env bash
# End-to-end verification with only Docker on the machine:
#   1. docker compose up (app + PostgreSQL + simulator)
#   2. post the failure scenario (tests/fixtures/scenario.json) in phases and compare
#      every answer with the hand-computed results
#   3. docker compose down + up (volume kept) and check the results are still there
# Set VERIFY_SKIP_RESTART=1 to skip step 3. Leaves the stack running; `make down` stops it.
set -euo pipefail
cd "$(dirname "$0")/.."

PORT="${APP_PORT:-8080}"
# Git Bash on Windows rewrites /paths in arguments; this keeps docker's container paths intact.
export MSYS_NO_PATHCONV=1

wait_healthy() {
  for _ in $(seq 1 120); do
    if curl -sf "http://localhost:${PORT}/health" >/dev/null 2>&1; then return 0; fi
    sleep 1
  done
  echo "app did not become healthy on port ${PORT}" >&2
  docker compose logs --tail 30 app >&2
  return 1
}

checker() {
  docker compose run --rm --no-deps -T \
    -v "$PWD/scripts:/scripts:ro" -v "$PWD/tests/fixtures:/fixtures:ro" \
    simulator python -u /scripts/verify.py "$@"
}

echo "==> docker compose up -d --build"
docker compose up -d --build
wait_healthy

echo "==> failure scenario"
out="$(checker run)" || { echo "$out"; exit 1; }
echo "$out"
suffix="$(echo "$out" | sed -n 's/^SUFFIX=//p')"

if [ "${VERIFY_SKIP_RESTART:-0}" != "1" ]; then
  echo "==> docker compose down (volume kept) + up"
  docker compose down
  docker compose up -d
  wait_healthy
  checker check "$suffix"
fi

echo "==> simulator (independent answers, last 5 races)"
docker compose logs --no-log-prefix simulator | grep -E 'MATCH|MISMATCH' | tail -5 || echo "  (no simulated race finished yet)"
echo "==> verify OK"
