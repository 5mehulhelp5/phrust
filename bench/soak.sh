#!/bin/bash
# Long-running stability soak for a resident worker.
#
# Everything measured so far runs for minutes. A resident server's failures are
# not minute-shaped: a leak of a few kilobytes a request is invisible for an hour
# and fatal overnight, and a state leak that appears only after a worker has been
# recycled a few hundred times cannot be seen at all in a ten-minute run.
#
# So this runs for hours and records a time series rather than a summary. It
# samples, every slice:
#
#   rps        throughput, to see whether it decays
#   unreset    live shared instances still holding the previous request's state.
#              Healthy is 0, exactly. This is the one that must never move.
#   tracked    objects the application's resetter will walk
#   php_mb     memory the worker reports holding after its boundary ran
#   pss_mb     the whole worker tree's real memory cost, from /proc
#   served     the worker's request counter, which resets on recycle
#
# and re-checks correctness after every slice, because correct-then-degrading is
# how a resident application actually fails: WordPress under worker mode returned
# HTTP 200 with the right <title> and silently missing stylesheets.
#
# It ABORTS the moment isolation or correctness breaks, rather than finishing the
# run and reporting an average. An average over a broken boundary is worse than
# no number.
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
HOURS=${HOURS:-4}
SLICE=${SLICE:-30}          # seconds of load per sample
C=${C:-8}
MIN_BYTES=${MIN_BYTES:-50000}
PREBOOT=${PREBOOT:-true}
OUT=${OUT:-/tmp/phrust-soak.tsv}
LOG=${LOG:-/tmp/phrust-soak.log}

cleanup() { pkill -9 -f "target/release/phrust" 2>/dev/null; wait 2>/dev/null; }
trap cleanup EXIT; cleanup; sleep 2

H1="Host: $HOSTHDR"
H2="X-Forwarded-Proto: https"
PORT=18320

pss_mb() {
python3 - <<'PY'
import os
total = 0
for pid in os.listdir("/proc"):
    if not pid.isdigit():
        continue
    try:
        if b"release/phrust" not in open(f"/proc/{pid}/cmdline", "rb").read():
            continue
        roll = open(f"/proc/{pid}/smaps_rollup").read()
    except OSError:
        continue
    total += sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Pss:"))
print(total // 1024)
PY
}

hdr() { # header-name
  curl -s -m 30 -H "$H1" -H "$H2" -D - -o /dev/null "http://127.0.0.1:$PORT/" |
    awk -F': ' -v k="$1" 'tolower($1)==k {gsub(/\r/,"",$2); print $2}'
}

page() { # path -> "status|bytes|title"
  local body status
  body=$(curl -s -m 60 -H "$H1" -H "$H2" -w '\n%{http_code}' "http://127.0.0.1:$PORT$1")
  status=${body##*$'\n'}
  body=${body%$'\n'*}
  printf '%s|%s|%s' "$status" "$(printf '%s' "$body" | wc -c)" \
    "$(grep -o '<title>[^<]*</title>' <<<"$body" | head -1 | sed 's/<[^>]*>//g')"
}

./target/release/phrust serve --listen 127.0.0.1:$PORT \
  --worker /work/docs/fixtures/mcube/phrust-worker.php \
  --docroot "$PUB" --index mcube.php --children "$WORKERS" --mode worker \
  --preboot "$PREBOOT" >"$LOG" 2>&1 &

for _ in $(seq 300); do
  [ "$(curl -s -m 5 -H "$H1" -H "$H2" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/")" = 200 ] && break
  sleep 1
done

# A baseline every later sample is compared against, so "it changed" is a fact
# rather than a recollection.
IFS='|' read -r base_status base_bytes base_title <<< "$(page /)"
if [ "$base_status" != 200 ] || [ "$base_bytes" -lt "$MIN_BYTES" ]; then
  echo "ABORT: baseline served HTTP $base_status / $base_bytes bytes"
  tail -20 "$LOG"
  exit 1
fi

printf 'elapsed_s\trps\tunreset\ttracked\tphp_mb\tpss_mb\tserved\tbytes\n' > "$OUT"
echo "=== soak: ${HOURS}h, $WORKERS workers, preboot=$PREBOOT ==="
echo "  baseline: $base_bytes bytes, title '$base_title'"
echo "  writing $OUT"
printf '  %-9s %9s %8s %8s %8s %8s %9s\n' elapsed rps unreset tracked php_MB pss_MB served

started=$SECONDS
deadline=$(( SECONDS + HOURS * 3600 ))
worst_unreset=0
samples=0
misses=0

while [ "$SECONDS" -lt "$deadline" ]; do
  rps=$(./bench/bin/oha -z "${SLICE}s" -c "$C" --no-tui -H "$H1" -H "$H2" \
    "http://127.0.0.1:$PORT/" 2>/dev/null | awk '/Requests\/sec/ {print $2}')

  unreset=$(hdr x-mcube-unreset)
  tracked=$(hdr x-mcube-tracked)
  php_mb=$(( $(hdr x-mcube-memory) / 1048576 ))
  served=$(hdr x-mcube-served)
  pss=$(pss_mb)
  elapsed=$(( SECONDS - started ))
  samples=$(( samples + 1 ))

  # Correctness, after the load rather than before it.
  IFS='|' read -r st by ti <<< "$(page /)"
  IFS='|' read -r lst lby lti <<< "$(page /customer/account/login/)"
  IFS='|' read -r mst mby mti <<< "$(page /no-such-page-xyz)"

  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
    "$elapsed" "$rps" "${unreset:-?}" "${tracked:-?}" "$php_mb" "$pss" "${served:-?}" "$by" >> "$OUT"
  printf '  %-9s %9s %8s %8s %8s %8s %9s\n' \
    "${elapsed}s" "$rps" "${unreset:-?}" "${tracked:-?}" "$php_mb" "$pss" "${served:-?}"

  # "Could not read it" is not "read a bad value". Conflating them aborts a
  # clean run on a sample taken while a worker was recycling — which is exactly
  # what happened the first time this ran. A missing reading is retried once and
  # then counted, and only a value that is present and non-zero is a failure.
  if [ -z "$unreset" ]; then
    sleep 2
    unreset=$(hdr x-mcube-unreset)
  fi
  if [ -z "$unreset" ]; then
    misses=$(( misses + 1 ))
    echo "  note at ${elapsed}s: no diagnostic headers on this sample (${misses} so far)"
    if [ "$misses" -gt 10 ]; then
      echo "  ABORT at ${elapsed}s: the worker stopped reporting entirely."
      exit 1
    fi
  elif [ "$unreset" != 0 ]; then
    echo "  ABORT at ${elapsed}s: unreset=${unreset}. At least one class carried"
    echo "  request state across the boundary; every number after this is void."
    exit 1
  fi
  # An application error the page still renders around is invisible in the
  # status and the title. The 88-minute failure this harness first found showed
  # up in the server log before it showed up in any response.
  # `grep -c || echo 0` emits TWO zeros when there are no matches: grep prints
  # its count of 0 and exits 1, so the fallback fires as well. The comparison
  # then fails with "integer expected" and the guard silently does nothing.
  errors=$(grep -c 'MCube request failed' "$LOG" 2>/dev/null)
  errors=${errors:-0}
  if [ "$errors" -gt "${errors_seen:-0}" ]; then
    echo "  ABORT at ${elapsed}s: the application logged $(( errors - ${errors_seen:-0} )) failed"
    echo "  request(s). The response may still look correct; the log does not."
    exit 1
  fi
  errors_seen=$errors

  if [ "$st" != 200 ] || [ "$by" -lt "$MIN_BYTES" ] || [ "$ti" != "$base_title" ]; then
    echo "  ABORT at ${elapsed}s: home became HTTP $st / $by bytes / '$ti'"
    echo "  (baseline was $base_status / $base_bytes / '$base_title')"
    exit 1
  fi
  if [ "$lti" = "$ti" ] || [ "$mst" != 404 ]; then
    echo "  ABORT at ${elapsed}s: routing degraded — login title '$lti' against"
    echo "  home '$ti', missing page returned $mst rather than 404."
    exit 1
  fi
done

echo
echo "=== survived ${HOURS}h over $samples samples ==="
awk -F'\t' 'BEGIN { wu = 0 } NR>1 {
  n++; rps[n]=$2; if ($6+0>maxpss) maxpss=$6; if (minpss==0||$6+0<minpss) minpss=$6
  if (n==1) firstpss=$6
  lastpss=$6; if ($3+0>wu) wu=$3
}
END {
  asort(rps)
  printf "  rps      median %.0f   min %.0f   max %.0f\n", rps[int(n/2)+1], rps[1], rps[n]
  printf "  pss MB   first %s   last %s   min %s   max %s\n", firstpss, lastpss, minpss, maxpss
  printf "  unreset  worst %s\n", wu
  printf "  A last PSS materially above the first is a leak the run was long\n"
  printf "  enough to see. Compare against the spread, not against zero.\n"
}' "$OUT"
