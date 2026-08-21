#!/bin/bash
# Which ini directive makes FrankenPHP SLOWER on Magento?
#
# ANSWERED, 2026-08-21: none of them. All five variants land between 100 and 111
# req/s, with the between-variant spread no larger than the within-variant spread
# across rounds. The claim this script was written to investigate — that the
# shared tuned ini penalised FrankenPHP (73 req/s against 90 on its own) — is
# withdrawn; it came from comparing two three-way runs against one control run,
# which is not a controlled test.
#
# Kept because it is the controlled test, and because the level it measures
# (~105 req/s alone against 73-90 with three servers resident) is the evidence
# that absolute numbers do not transfer between harnesses, only ratios within
# one run. Re-run it before believing any new claim about FrankenPHP's ini.
#
# NOTE: the frankenphp block below MUST span lines. Caddy rejects
# `frankenphp { num_threads 4 }` on one line with "Unexpected next token after
# '{' on same line", the server never starts, and oha against a closed port
# counts failed connections as requests — which is where this script's first
# run got 1.2 million req/s for a Magento page.
#
# The vacuity guard below is not optional. A first version of this script had no
# size check, never got Magento ready inside its timeout, and cheerfully reported
# 1.2 MILLION req/s for all four variants — it was timing an error page. A
# benchmark that cannot tell you it measured nothing will happily tell you
# anything.
set -u
PUB=/work/apps/magento/pub
B=/tmp/fp-bisect
MIN_BYTES=${MIN_BYTES:-50000}   # the Magento homepage is ~108 kB
READY_SECONDS=${READY_SECONDS:-600}
rm -rf $B; mkdir -p $B
cleanup() { pkill -9 -f frankenphp 2>/dev/null; }
trap cleanup EXIT; cleanup; sleep 1

cat > $B/Caddyfile <<EOF
{
	auto_https off
	admin off
	frankenphp {
		num_threads 4
	}
}
:18251 {
	root $PUB
	php_server
}
EOF

variant() { mkdir -p $B/$1; printf '%s\n' "$2" > $B/$1/zz.ini; }

COMMON="memory_limit=2G
opcache.enable=1
opcache.max_accelerated_files=60000
opcache.interned_strings_buffer=32"

variant native   "memory_limit=2G"
variant tuned    "$COMMON
opcache.memory_consumption=512
opcache.validate_timestamps=0
opcache.jit_buffer_size=64M"
variant vt_on    "$COMMON
opcache.memory_consumption=512
opcache.validate_timestamps=1
opcache.jit_buffer_size=64M"
variant nojitbuf "$COMMON
opcache.memory_consumption=512
opcache.validate_timestamps=0"
variant mem128   "$COMMON
opcache.memory_consumption=128
opcache.validate_timestamps=0
opcache.jit_buffer_size=64M"

NAMES="native tuned vt_on nojitbuf mem128"
declare -A got size
echo "=== FrankenPHP only, one ini directive at a time, oha -c 8 -z 10s ==="
for r in 1 2; do
  for n in $NAMES; do
    PHP_INI_SCAN_DIR=$B/$n ./bench/bin/frankenphp run --config $B/Caddyfile >/dev/null 2>&1 &
    ready=0
    for _ in $(seq $READY_SECONDS); do
      bytes=$(curl -s -m 120 http://127.0.0.1:18251/ | wc -c)
      if [ "$bytes" -ge "$MIN_BYTES" ]; then ready=1; size[$n]=$bytes; break; fi
      sleep 1
    done
    if [ $ready -eq 0 ]; then
      echo "  ABORT [$n]: never served a page of >= $MIN_BYTES bytes (last: ${bytes:-0})."
      echo "  Refusing to report a number for a server that is not doing the work."
      exit 1
    fi
    ./bench/bin/oha -z 8s -c 8 --no-tui http://127.0.0.1:18251/ >/dev/null 2>&1
    got[$n]=$(./bench/bin/oha -z 10s -c 8 --no-tui http://127.0.0.1:18251/ 2>/dev/null | awk '/Requests\/sec/ {print $2}')
    # `wait` on the killed job, so bash does not print "Killed" for each one.
    pkill -9 -f frankenphp 2>/dev/null; wait 2>/dev/null; sleep 2
  done
  printf "  round %s:" "$r"
  for n in $NAMES; do printf "  %s=%s(%sB)" "$n" "${got[$n]}" "${size[$n]}"; done
  echo
done
