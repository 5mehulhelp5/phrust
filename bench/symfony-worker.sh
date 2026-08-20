#!/bin/bash
# Symfony, worker mode against request-cycle, same application and same worker
# count. Interleaved rounds, because the two must be measured under identical
# conditions rather than one after the other.
set -u
APP=/work/apps/symfony
N=${N:-500}
C=${C:-4}
CHILDREN=${CHILDREN:-4}
ROUNDS=${ROUNDS:-3}

start() { # mode, port, extra args
  local mode=$1 port=$2; shift 2
  ./target/debug/phrust serve --listen 127.0.0.1:"$port" --docroot $APP/public \
     --mode "$mode" --children $CHILDREN "$@" >/tmp/bench-$mode.log 2>&1 &
  for _ in $(seq 120); do
    curl -s -m 5 "http://127.0.0.1:$port/whoami" | grep -q WHOAMI && return 0
    sleep 0.5
  done
  echo "  $mode never became ready"; return 1
}

rps() { ab -n "$N" -c "$C" -q "$1" 2>/dev/null | awk '/Requests per second/ {print $4}'; }

# The worker script lives with the other Symfony fixtures; install it the way
# the documentation tells operators to.
cp /work/docs/fixtures/symfony/public/phrust-worker.php $APP/public/phrust-worker.php

pkill -9 -f "target/debug/phrust" 2>/dev/null
start worker 18195 --worker $APP/public/phrust-worker.php || exit 1
start request-cycle 18196 || exit 1

# Warm both: opcache, the realpath cache and Symfony's own caches are all cold
# on the first requests and would flatter whichever ran second.
for _ in $(seq 200); do
  curl -s -o /dev/null http://127.0.0.1:18195/whoami
  curl -s -o /dev/null http://127.0.0.1:18196/whoami
done

echo "=== Symfony 7.4, $CHILDREN workers each, $N requests, concurrency $C ==="
for r in $(seq $ROUNDS); do
  w=$(rps http://127.0.0.1:18195/whoami)
  c=$(rps http://127.0.0.1:18196/whoami)
  echo "  round $r   worker ${w:-?} req/s   request-cycle ${c:-?} req/s"
done

echo "=== boots per 12 requests ==="
echo -n "  worker:        "
for _ in $(seq 12); do curl -s -D - -o /dev/null http://127.0.0.1:18195/whoami | grep -i "^x-phrust-boot" | cut -d' ' -f2 | tr -d '\r'; done | sort -u | wc -l
pkill -9 -f "target/debug/phrust" 2>/dev/null
