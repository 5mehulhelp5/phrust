#!/bin/bash
# What worker mode is worth for one application, against phrust's own
# php-fpm-equivalent mode. Same binary, same application, same worker count, so
# the isolation model is the only variable.
#
#   bench/worker-gain.sh /work/apps/symfony /whoami
#   bench/worker-gain.sh /work/apps/laravel /up
set -u
source "$(dirname "${BASH_SOURCE[0]}")/children.sh"
APP=${1:?usage: worker-gain.sh <app-root> <ready-path>}
PATH_=${2:?usage: worker-gain.sh <app-root> <ready-path>}
N=${N:-1000}
C=${C:-8}
CHILDREN=${CHILDREN:-4}
ROUNDS=${ROUNDS:-4}
WORKER=$APP/public/phrust-worker.php

start() { # mode port extra...
  local mode=$1 port=$2; shift 2
  ./target/debug/phrust serve --listen 127.0.0.1:"$port" --docroot "$APP/public" \
     --mode "$mode" --children $CHILDREN "$@" >/tmp/bench-$mode.log 2>&1 &
  for _ in $(seq 120); do
    [ "$(curl -s -m 5 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port$PATH_")" = 200 ] && return 0
    sleep 0.5
  done
  echo "  $mode never became ready"; return 1
}

rps() { ab -n "$N" -c "$C" -q "$1" 2>/dev/null | awk '/Requests per second/ {print $4}'; }

stop_benchmark_jobs
start worker 18195 --worker "$WORKER" || exit 1
start request-cycle 18196 || exit 1

# Warm both: opcache and the framework's own caches are cold at first and would
# flatter whichever ran second.
for _ in $(seq 400); do
  curl -s -o /dev/null "http://127.0.0.1:18195$PATH_"
  curl -s -o /dev/null "http://127.0.0.1:18196$PATH_"
done

echo "=== $(basename "$APP"): $CHILDREN workers each, ab -n $N -c $C, path $PATH_ ==="
for r in $(seq $ROUNDS); do
  echo "  round $r   worker $(rps "http://127.0.0.1:18195$PATH_") req/s   request-cycle $(rps "http://127.0.0.1:18196$PATH_") req/s"
done

echo -n "  kernels built over 12 worker requests: "
for _ in $(seq 12); do
  curl -s -D - -o /dev/null "http://127.0.0.1:18195$PATH_" | grep -i '^x-phrust-boot' | cut -d' ' -f2 | tr -d '\r'
done | sort -u | wc -l
stop_benchmark_jobs
