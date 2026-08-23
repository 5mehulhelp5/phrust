#!/bin/bash
# What does one more resident worker cost, on each server?
#
# This is the question phrust's process model should be able to answer better
# than a threaded one, and it is not the same question as throughput.
#
# mcube's own preload measurement found the reason it matters, while deciding
# AGAINST preload: "per-thread cost is the materialised config array graph,
# which is DATA, and opcache holds CODE". A threaded server shares compiled code
# between workers and cannot share the built container. A forking server shares
# both, because copy-on-write does not care which it is.
#
# phrust does not currently take that win: in worker mode the zygote does not
# pre-boot the application (zygote.rs, keeps_warm_heap() is false for Worker),
# so every child boots its own copy and costs what a thread costs. This measures
# the baseline both servers are at today, so the size of that unclaimed prize is
# a number rather than an argument.
#
# Σ PSS is the honest metric: it attributes a shared page once, divided among
# the processes mapping it. Σ RSS counts it in every process and flatters any
# design that shares.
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
WARM=${WARM:-60}
B=/tmp/mcube-mem

cleanup() {
  pkill -9 -f "target/release/phrust" 2>/dev/null
  pkill -9 -f frankenphp 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT
rm -rf $B; mkdir -p $B
export HOME=$B XDG_CONFIG_HOME=$B XDG_DATA_HOME=$B

H1="Host: $HOSTHDR"
H2="X-Forwarded-Proto: https"

mem() { # pattern -> "procs|RSS_MB|PSS_MB"
python3 - "$1" <<'PY'
import os, sys
want = sys.argv[1]
procs = rss = pss = 0
for pid in os.listdir("/proc"):
    if not pid.isdigit():
        continue
    try:
        cmd = open(f"/proc/{pid}/cmdline", "rb").read()
        if want.encode() not in cmd:
            continue
        roll = open(f"/proc/{pid}/smaps_rollup").read()
    except OSError:
        continue
    r = sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Rss:"))
    p = sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Pss:"))
    if r:
        procs += 1; rss += r; pss += p
print(f"{procs}|{rss//1024}|{pss//1024}")
PY
}

warm() { # port
  for _ in $(seq 240); do
    [ "$(curl -s -m 5 -H "$H1" -H "$H2" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$1/")" = 200 ] && break
    sleep 1
  done
  # Every worker must have served, or an unused one flatters the total: it has
  # written to nothing, so it still shares everything it was given.
  ./bench/bin/oha -z "${WARM}s" -c 16 --no-tui -H "$H1" -H "$H2" \
    "http://127.0.0.1:$1/" >/dev/null 2>&1
}

frankenphp_at() { # workers
  cleanup; sleep 3
  cat > $B/Caddyfile <<EOF
{
	auto_https off
	admin off
	frankenphp {
		# Matched to the worker count. Left unset, FrankenPHP starts 2x NumCPU
		# threads (40 on this box) whatever the worker count says, which puts a
		# large fixed pool into every arm and hides what a worker really costs.
		# (No backticks in this comment: the heredoc is unquoted, so they would
		# run as a command.)
		num_threads $(( $1 * 2 ))
		worker {
			file $PUB/mcube.php
			num $1
		}
	}
}
:18310 {
	root $PUB
	handle {
		rewrite * /mcube.php
		php
	}
}
EOF
  ./bench/bin/frankenphp run --config $B/Caddyfile >/dev/null 2>&1 &
  warm 18310
  mem "frankenphp"
}

phrust_at() { # workers [preboot]
  cleanup; sleep 3
  ./target/release/phrust serve --listen 127.0.0.1:18311 \
    --worker /work/docs/fixtures/mcube/phrust-worker.php \
    --docroot "$PUB" --index mcube.php --children "$1" --mode worker \
    --preboot "${2:-false}" >/dev/null 2>&1 &
  warm 18311
  mem "release/phrust"
}

row() { # label workers result
  IFS='|' read -r procs rss pss <<< "$3"
  printf "  %-12s %8s %10s %10s %10s %12s\n" "$1" "$2" "$procs" "$rss" "$pss" \
    "$(awk -v p="$pss" -v n="$2" 'BEGIN{printf "%.1f", p/n}')"
}

echo "=== cost of one more resident worker (mcube, Magento 2.4.9) ==="
printf "  %-12s %8s %10s %10s %10s %12s\n" server workers procs "ΣRSS MB" "ΣPSS MB" "PSS/worker"
for n in 1 2 4 8; do
  row frankenphp    "$n" "$(frankenphp_at "$n")"
  row phrust        "$n" "$(phrust_at "$n" false)"
  row "phrust+pre"  "$n" "$(phrust_at "$n" true)"
done
echo
echo "  PSS/worker falling with worker count means the server shares what it adds."
echo "  Flat means each worker costs a full copy."
