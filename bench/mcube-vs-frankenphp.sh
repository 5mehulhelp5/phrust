#!/bin/bash
# The same resident Magento worker on both servers.
#
# Every earlier phrust-against-FrankenPHP comparison used a synthetic worker or
# a framework demo. This one runs mcube — a real resident Magento architecture —
# on both, which makes it a comparison of servers rather than of worker scripts:
#
#   FrankenPHP  pub/mcube.php as a worker, per mcube's own Caddyfile.worker
#   phrust      the same mcube/worker.php, through
#               docs/fixtures/mcube/phrust-worker.php
#
# The phrust side pays one extra PHP function call per request: the adapter
# defines frankenphp_handle_request() as a delegate to phrust_handle_request()
# so that mcube runs unpatched. That is the cost of not forking the application,
# and it is left in rather than optimised away, because removing it would mean
# comparing two different worker scripts.
#
# WORKER COUNT: mcube's shipped Caddyfile says `num 1` deliberately, so that a
# cross-request state leak cannot hide behind which worker answered. That is the
# right default for correctness and the wrong one for a throughput comparison,
# so both servers here get the same WORKERS and the deviation is stated.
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
ROUNDS=${ROUNDS:-6}
C=${C:-8}
REQ=${REQ:-/}
MIN_BYTES=${MIN_BYTES:-50000}
B=/tmp/mcube-vs

cleanup() {
  pkill -9 -f "target/release/phrust" 2>/dev/null
  pkill -9 -f frankenphp 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT; cleanup; sleep 1
rm -rf $B; mkdir -p $B || { echo "cannot create $B"; exit 1; }

# Caddy writes a config autosave and TLS storage under $HOME/.config and
# $HOME/.local. In a container running as a uid with no home directory those are
# `/`, and it logs permission errors on every start. Harmless, but they bury the
# lines that matter when a start actually fails.
export HOME=$B XDG_CONFIG_HOME=$B XDG_DATA_HOME=$B

H1="Host: $HOSTHDR"
H2="X-Forwarded-Proto: https"

# FrankenPHP, following mcube's Caddyfile.worker: static and media off disk,
# everything dynamic to the resident worker.
#
# EVERY BRACE BLOCK BELOW MUST SPAN LINES. Caddy rejects `handle @x { y }` on one
# line with "Unexpected next token after '{' on same line", the server never
# starts, and a benchmark then measures a closed port. This has now cost two
# separate debugging rounds in this repository; mcube's own Caddyfiles are
# written out longhand for the same reason.
cat > $B/Caddyfile <<EOF
{
	auto_https off
	admin off
	grace_period 35s
	frankenphp {
		worker {
			file $PUB/mcube.php
			num $WORKERS
		}
	}
}
:18296 {
	root $PUB
	@static_versioned path_regexp sver ^/static/version[^/]+/(.*)\$
	rewrite @static_versioned /static/{re.sver.1}
	handle /static/* {
		@on_disk file
		handle @on_disk {
			file_server
		}
		handle {
			@res path_regexp sres ^/static/(.*)\$
			rewrite @res /static.php?resource={re.sres.1}
			php_server
		}
	}
	handle /media/* {
		@on_disk file
		handle @on_disk {
			file_server
		}
		handle {
			rewrite * /get.php
			php_server
		}
	}
	handle {
		rewrite * /mcube.php
		php
	}
}
EOF

./bench/bin/frankenphp run --config $B/Caddyfile > $B/frankenphp.log 2>&1 &

./target/release/phrust serve --listen 127.0.0.1:18297 \
  --worker /work/docs/fixtures/mcube/phrust-worker.php \
  --docroot "$PUB" --index mcube.php --children "$WORKERS" --mode worker >/dev/null 2>&1 &

PORTS=(18296 18297)
NAMES=(frankenphp phrust)

for p in "${PORTS[@]}"; do
  for _ in $(seq 300); do
    [ "$(curl -s -m 90 -H "$H1" -H "$H2" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$p$REQ")" = 200 ] && break
    sleep 1
  done
done

echo "=== doing the same work? ==="
sizes=""
for i in 0 1; do
  p=${PORTS[$i]}
  code=$(curl -s -m 90 -H "$H1" -H "$H2" -o $B/body-$p.html -w '%{http_code}' "http://127.0.0.1:$p$REQ")
  bytes=$(wc -c < $B/body-$p.html)
  unreset=$(curl -s -m 90 -H "$H1" -H "$H2" -D - -o /dev/null "http://127.0.0.1:$p$REQ" |
    awk -F': ' 'tolower($1)=="x-mcube-unreset"{gsub(/\r/,"",$2); print $2}')
  printf "  %-11s :%s  HTTP %s  %s bytes  unreset=%s\n" "${NAMES[$i]}" "$p" "$code" "$bytes" "${unreset:-?}"
  if [ "$code" != 200 ] || [ "$bytes" -lt "$MIN_BYTES" ]; then
    echo "  ABORT: ${NAMES[$i]} served HTTP $code / $bytes bytes, under the $MIN_BYTES floor."
    # Say WHY, rather than leaving the operator to guess. A harness that only
    # reports "it did not answer" costs a debugging round every time.
    [ -f $B/frankenphp.log ] && { echo "  --- frankenphp log ---"; tail -15 $B/frankenphp.log | sed 's/^/  /'; }
    exit 1
  fi
  if [ "${unreset:-1}" != 0 ]; then
    echo "  ABORT: ${NAMES[$i]} reports unreset=${unreset:-?}; the boundary leaked and no"
    echo "  speed number from it means anything."
    exit 1
  fi
  sizes="$sizes $bytes"
done
if [ "$(echo $sizes | tr ' ' '\n' | sort -u | wc -l)" -ne 1 ]; then
  echo "  ABORT: the two servers returned different page sizes ($sizes)."
  exit 1
fi

rps() {
  ./bench/bin/oha -z 12s -c "$C" --no-tui -H "$H1" -H "$H2" \
    "http://127.0.0.1:$1$REQ" 2>/dev/null | awk '/Requests\/sec/ {print $2}'
}
for _ in 1 2; do
  for p in "${PORTS[@]}"; do
    ./bench/bin/oha -z 8s -c "$C" --no-tui -H "$H1" -H "$H2" "http://127.0.0.1:$p$REQ" >/dev/null 2>&1
  done
done

echo
echo "=== mcube on both servers — $WORKERS workers each, oha -c $C, $REQ ==="
printf "  %-7s %16s %16s\n" round frankenphp phrust
declare -A got
for r in $(seq "$ROUNDS"); do
  # Rotate: whoever is measured on the cool CPU wins otherwise.
  if [ $((r % 2)) -eq 0 ]; then
    got[18296]=$(rps 18296); got[18297]=$(rps 18297)
  else
    got[18297]=$(rps 18297); got[18296]=$(rps 18296)
  fi
  printf "  %-7s %16s %16s\n" "$r" "${got[18296]}" "${got[18297]}"
done
