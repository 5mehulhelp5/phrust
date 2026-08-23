#!/bin/bash
# Does the resident worker's isolation hold, or does it degrade?
#
# The speed number is worthless if the boundary leaks, and the failure mode is
# quiet: WordPress under worker mode returned HTTP 200 with the correct <title>
# and silently missing stylesheets, degrading per child over several requests.
# A throughput harness cannot see that.
#
# So this applies sustained load across several URLs and, between rounds, reads
# the worker's own instruments:
#
#   x-mcube-unreset       live shared instances still holding the last request's
#                         state. Healthy is 0, exactly, on every request.
#   x-mcube-memory        bytes held after the boundary ran.
#   x-mcube-memory-floor  the lowest that has been. Held == floor means flat.
#   x-mcube-tracked       objects the resetter will walk. Should not climb without
#                         bound.
#
# One child on purpose, for the reason mcube's own Caddyfile gives for `num 1`:
# with several workers, sequential requests land on arbitrary ones and a leak
# hides behind a coin flip.
set -u

# BUILD GUARD. Rebuild before measuring, always.
#
# Two "failures" in this repository were measurements of a stale release binary
# built before the fix under test existed — an fd-hygiene check that was present
# in the source, absent from the binary, and therefore absent from the result.
# A benchmark that runs whatever happens to be on disk is measuring history.
if ! cargo build --release -p phrust >/dev/null 2>&1; then
  echo "ABORT: cannot build the release binary; refusing to measure a stale one."
  exit 1
fi
ROOT=${MCUBE_ROOT:-/mcube}
PUB=$ROOT/pub
HOSTHDR=${MCUBE_HOST:-mcube.test}
ROUNDS=${ROUNDS:-8}
C=${C:-8}
LOAD=${LOAD:-10s}
PORT=18295

cleanup() { pkill -9 -f "target/release/phrust" 2>/dev/null; wait 2>/dev/null; }
trap cleanup EXIT; cleanup; sleep 1

H1="Host: $HOSTHDR"
H2="X-Forwarded-Proto: https"

./target/release/phrust serve --listen 127.0.0.1:$PORT \
  --worker /work/docs/fixtures/mcube/phrust-worker.php \
  --docroot "$PUB" --index mcube.php --children 1 --mode worker >/dev/null 2>&1 &

for _ in $(seq 240); do
  [ "$(curl -s -m 90 -H "$H1" -H "$H2" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/")" = 200 ] && break
  sleep 1
done

# A mix, because one URL exercises one path and a leak may live on another.
URLS=(/ /customer/account/login/ /customer/account/create/ /no-such-page-xyz)

hdr() { # header-name -> value on a fresh request
  curl -s -m 90 -H "$H1" -H "$H2" -D - -o /dev/null "http://127.0.0.1:$PORT/" |
    awk -F': ' -v k="$1" 'tolower($1)==k {gsub(/\r/,"",$2); print $2}'
}

echo "=== mcube isolation soak: $ROUNDS rounds of ${LOAD} across ${#URLS[@]} URLs, 1 worker ==="
printf "  %-6s %9s %9s %12s %12s %9s %s\n" round unreset tracked held-MB floor-MB served titles-ok
worst_unreset=0
for r in $(seq "$ROUNDS"); do
  for u in "${URLS[@]}"; do
    ./bench/bin/oha -z "$LOAD" -c "$C" --no-tui -H "$H1" -H "$H2" \
      "http://127.0.0.1:$PORT$u" >/dev/null 2>&1
  done

  # Correctness has to be re-checked after load, not only before it.
  ok=yes
  home=$(curl -s -m 90 -H "$H1" -H "$H2" "http://127.0.0.1:$PORT/" | grep -o '<title>[^<]*</title>' | head -1)
  login=$(curl -s -m 90 -H "$H1" -H "$H2" "http://127.0.0.1:$PORT/customer/account/login/" | grep -o '<title>[^<]*</title>' | head -1)
  miss=$(curl -s -m 90 -H "$H1" -H "$H2" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/no-such-page-xyz")
  [ -z "$home" ] || [ "$home" = "$login" ] || [ "$miss" != 404 ] && ok=no

  unreset=$(hdr x-mcube-unreset)
  tracked=$(hdr x-mcube-tracked)
  held=$(hdr x-mcube-memory)
  floor=$(hdr x-mcube-memory-floor)
  served=$(hdr x-mcube-served)
  [ "${unreset:-0}" -gt "$worst_unreset" ] 2>/dev/null && worst_unreset=${unreset:-0}

  printf "  %-6s %9s %9s %12s %12s %9s %s\n" "$r" "${unreset:-?}" "${tracked:-?}" \
    "$(( ${held:-0} / 1048576 ))" "$(( ${floor:-0} / 1048576 ))" "${served:-?}" "$ok"
done

echo
if [ "$worst_unreset" -eq 0 ]; then
  echo "  isolation held: unreset was 0 on every sample"
else
  echo "  ISOLATION FAILED: unreset reached $worst_unreset — at least one class carried"
  echo "  request state across the boundary, and the speed numbers mean nothing."
  exit 1
fi
