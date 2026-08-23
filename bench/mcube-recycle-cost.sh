#!/bin/bash
# What does re-booting a recycled worker cost?
#
# mcube recycles a worker every MCUBE_MAX_REQUESTS requests as a security
# control: it bounds how many customers one undetected isolation failure can
# reach. The cost is a full Magento boot each time, and phrust pays it in full
# because the zygote does not pre-boot in worker mode — every child runs the
# worker script from scratch (zygote.rs: keeps_warm_heap() is false for Worker).
#
# This measures the same server with recycling on and off. The difference is the
# prize for making a recycle a fork() from a pre-booted zygote instead of a boot,
# which is the one thing phrust's process model can do and a threaded server
# cannot.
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
WORKERS=${WORKERS:-4}
ROUNDS=${ROUNDS:-4}
C=${C:-8}
PORT=18298

cleanup() {
  pkill -9 -f "target/release/phrust" 2>/dev/null
  # `wait` on the killed job, so bash does not print "Killed" for each arm, and
  # so the port is actually free before the next arm binds it.
  wait 2>/dev/null
}
trap cleanup EXIT

H1="Host: $HOSTHDR"
H2="X-Forwarded-Proto: https"

run() { # label  max_requests  [preboot]
  cleanup; sleep 5
  local t0 t1
  t0=$(date +%s.%N)
  MCUBE_MAX_REQUESTS=$2 ./target/release/phrust serve --listen 127.0.0.1:$PORT \
    --worker /work/docs/fixtures/mcube/phrust-worker.php \
    --docroot "$PUB" --index mcube.php --children "$WORKERS" --mode worker \
    --preboot "${3:-false}" >/dev/null 2>&1 &
  # -m 5, not -m 90. A readiness probe has to fail fast: 300 iterations of a
  # 90-second timeout is seven and a half hours of "still starting".
  for _ in $(seq 240); do
    [ "$(curl -s -m 5 -H "$H1" -H "$H2" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/")" = 200 ] && break
    sleep 1
  done
  t1=$(date +%s.%N)
  local boot; boot=$(awk -v a="$t0" -v b="$t1" 'BEGIN{printf "%.1f", b-a}')

  local bytes; bytes=$(curl -s -m 90 -H "$H1" -H "$H2" "http://127.0.0.1:$PORT/" | wc -c)
  if [ "$bytes" -lt 50000 ]; then echo "  ABORT: $1 served $bytes bytes"; exit 1; fi

  ./bench/bin/oha -z 8s -c $C --no-tui -H "$H1" -H "$H2" "http://127.0.0.1:$PORT/" >/dev/null 2>&1
  local vals=""
  for _ in $(seq "$ROUNDS"); do
    vals="$vals $(./bench/bin/oha -z 10s -c $C --no-tui -H "$H1" -H "$H2" \
      "http://127.0.0.1:$PORT/" 2>/dev/null | awk '/Requests\/sec/ {print $2}')"
  done
  printf "  %-28s cold-start %5.1fs   req/s:%s\n" "$1" "$boot" "$vals"
}

# The question preboot exists to answer: does asking for MORE isolation cost
# more? Recycling every 50 requests is 20x the isolation of the default. Without
# preboot each recycle is a full Magento boot; with it, a fork into an already
# built application.
echo "=== what recycling costs, $WORKERS workers, oha -c $C ==="
run "recycle 1000, plain"    1000 false
run "recycle 1000, preboot"  1000 true
run "recycle 50, plain"      50   false
run "recycle 50, preboot"    50   true
run "no recycling, plain"    0    false
