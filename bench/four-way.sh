#!/bin/bash
# phrust against FrankenPHP, same application, same worker script, same worker
# count. Run this whenever a performance claim is made — the point is to find out
# if we are actually faster, not to confirm that we are.
#
#   bench/four-way.sh /work/apps/symfony /whoami
#   bench/four-way.sh /work/apps/laravel /up
#
# All four servers run at once and are measured in interleaved rounds, so a
# machine that gets busy mid-run penalises all of them rather than whichever
# happened to go last.
set -u
APP=${1:?usage: four-way.sh <app-root> <path>}
REQ=${2:?usage: four-way.sh <app-root> <path>}
N=${N:-1000}
C=${C:-64}
WORKERS=${WORKERS:-4}
ROUNDS=${ROUNDS:-4}
PUB=$APP/public
WORKER=$PUB/phrust-worker.php

# FrankenPHP ships as a release binary, so phrust must be measured as one too.
# Comparing our debug build against their optimised one would be flattering in
# the wrong direction and simply wrong.
PHRUST=./target/release/phrust
[ -x "$PHRUST" ] || { echo "build phrust --release first: cargo build --release"; exit 1; }

cleanup() { pkill -9 -f "target/release/phrust" 2>/dev/null; pkill -9 -f frankenphp 2>/dev/null; }
trap cleanup EXIT
cleanup; sleep 1

ready() { # port
  for _ in $(seq 120); do
    [ "$(curl -s -m 5 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$1$REQ")" = 200 ] && return 0
    sleep 0.5
  done
  echo "  port $1 never became ready"; return 1
}

# ── phrust ──────────────────────────────────────────────────────────────────
$PHRUST serve --listen 127.0.0.1:18195 --docroot "$PUB" \
   --mode worker --worker "$WORKER" --children $WORKERS >/tmp/pw.log 2>&1 &
$PHRUST serve --listen 127.0.0.1:18196 --docroot "$PUB" \
   --mode request-cycle --children $WORKERS >/tmp/pr.log 2>&1 &

# ── FrankenPHP ──────────────────────────────────────────────────────────────
# num_threads must exceed the worker count; 4 workers + 1 is its minimum, so
# both servers still run the same number of concurrent PHP requests.
mkdir -p /tmp/fp
cat > /tmp/fp/worker.Caddyfile <<EOF
{
	auto_https off
	admin off
	frankenphp {
		num_threads $((WORKERS + 1))
		worker {
			file $WORKER
			num $WORKERS
		}
	}
}
:18197 {
	root $PUB
	@dynamic not file
	rewrite @dynamic /phrust-worker.php
	php
}
EOF
cat > /tmp/fp/classic.Caddyfile <<EOF
{
	auto_https off
	admin off
	frankenphp {
		num_threads $WORKERS
	}
}
:18198 {
	root $PUB
	php_server
}
EOF
./bench/bin/frankenphp run --config /tmp/fp/worker.Caddyfile >/tmp/fw.log 2>&1 &
./bench/bin/frankenphp run --config /tmp/fp/classic.Caddyfile >/tmp/fc.log 2>&1 &

for port in 18195 18196 18197 18198; do ready $port || exit 1; done

# ab is single-threaded and became the bottleneck long before the servers did:
# it capped both at ~50k req/s and reported a 5% gap where there was really
# 66-85%. oha drives load from several threads and does not.
if [ -x ./bench/bin/oha ]; then
  CLIENT="oha 8s"
  rps() { ./bench/bin/oha -z 8s -c "$C" --no-tui "$1" 2>/dev/null | awk '/Requests\/sec/ {print $2}'; }
else
  echo "  WARNING: bench/bin/oha missing, falling back to ab — it will cap around"
  echo "           50k req/s and understate any gap. Results are not trustworthy."
  CLIENT="ab -n $N"
  rps() { ab -n "$N" -c "$C" -q "$1" 2>/dev/null | awk '/Requests per second/ {print $4}'; }
fi

# Warm every server until it stops getting faster, rather than a fixed number of
# requests. A fixed warmup is a guess, and the guess was wrong: Laravel under
# phrust was still climbing after 300 requests each (3.7k, then 10.6k, then
# 14.1k), which would have been published as a loss it had not actually taken.
# Opcache fills, the framework resolves its lazy services, the allocator settles.
echo "  warming until throughput stops climbing..."
for port in 18195 18196 18197 18198; do
  previous=0
  for attempt in $(seq 8); do
    for _ in $(seq 400); do curl -s -o /dev/null "http://127.0.0.1:$port$REQ"; done
    current=$(rps "http://127.0.0.1:$port$REQ")
    # Stop once a round is within 5% of the one before it.
    settled=$(awk -v a="$previous" -v b="$current" \
      'BEGIN { print (a > 0 && b > 0 && (b - a) / a < 0.05) ? 1 : 0 }')
    [ "$settled" = "1" ] && break
    previous=$current
  done
  printf "    :%s settled at %s req/s after %s rounds\n" "$port" "$current" "$attempt"
done

echo "=== $(basename "$APP") $REQ — $WORKERS workers each, $CLIENT -c $C ==="
printf "  %-8s %14s %14s %14s %14s\n" round "phrust wrk" "phrust r-c" "franken wrk" "franken cls"
# Rotate which server is measured first. This machine's clocks swing between
# 1.9GHz and 5.2GHz under sustained load, so whichever runs while the CPU is
# coolest wins — measuring the four in a fixed order made a 1.8x difference look
# like 1.0x. Rotating spreads that penalty evenly.
for r in $(seq $ROUNDS); do
  case $((r % 4)) in
    0) a=$(rps "http://127.0.0.1:18195$REQ"); b=$(rps "http://127.0.0.1:18196$REQ")
       c=$(rps "http://127.0.0.1:18197$REQ"); d=$(rps "http://127.0.0.1:18198$REQ");;
    1) b=$(rps "http://127.0.0.1:18196$REQ"); c=$(rps "http://127.0.0.1:18197$REQ")
       d=$(rps "http://127.0.0.1:18198$REQ"); a=$(rps "http://127.0.0.1:18195$REQ");;
    2) c=$(rps "http://127.0.0.1:18197$REQ"); d=$(rps "http://127.0.0.1:18198$REQ")
       a=$(rps "http://127.0.0.1:18195$REQ"); b=$(rps "http://127.0.0.1:18196$REQ");;
    3) d=$(rps "http://127.0.0.1:18198$REQ"); a=$(rps "http://127.0.0.1:18195$REQ")
       b=$(rps "http://127.0.0.1:18196$REQ"); c=$(rps "http://127.0.0.1:18197$REQ");;
  esac
  printf "  %-8s %14s %14s %14s %14s\n" "$r" "$a" "$b" "$c" "$d"
done

# A worker that reboots per request is not a worker, and its throughput number
# would be meaningless. Distinct boot ids must be at most the worker count —
# fewer is fine and merely means a sequential series kept landing on the same
# warm worker, which is what FrankenPHP does. Twelve would mean no worker at all.
for port in 18195 18197; do
  n=$(for _ in $(seq 12); do
        curl -s -D - -o /dev/null "http://127.0.0.1:$port$REQ" \
          | grep -i '^x-phrust-boot' | cut -d' ' -f2 | tr -d '\r'
      done | sort -u | wc -l)
  verdict=ok
  [ "$n" -gt "$WORKERS" ] && verdict="NOT A WORKER — rebooting per request"
  echo "  kernels per 12 requests on :$port = $n (<= $WORKERS) $verdict"
done
