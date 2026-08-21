#!/bin/bash
# Correctness soak + throughput for the container-rollback worker.
set -u
PUB=/work/apps/magento/pub
cleanup() { pkill -9 -f "target/release/phrust" 2>/dev/null; }
trap cleanup EXIT; cleanup; sleep 1

start() { # port mode extra...
  ./target/release/phrust serve --listen 127.0.0.1:$1 --docroot $PUB --children 4 "${@:2}" >>/tmp/spike.log 2>&1 &
  for _ in $(seq 240); do
    [ "$(curl -s -m 60 -o /dev/null -w '%{http_code}' http://127.0.0.1:$1/)" != 000 ] && break
    sleep 1
  done
}

: > /tmp/spike.log
start 18260 --worker $PUB/phrust-worker-spike.php --mode worker
start 18261 --mode request-cycle

echo "=== correctness soak: 12 rounds of 4 URLs, worker vs request-cycle ==="
declare -A bad
for r in $(seq 12); do
  for path in / /customer/account/login/ /no-such-page-xyz /customer/account/create/; do
    w=$(curl -s -m 60 -w '|%{http_code}' "http://127.0.0.1:18260$path")
    c=$(curl -s -m 60 -w '|%{http_code}' "http://127.0.0.1:18261$path")
    wt=$(grep -o '<title>[^<]*</title>' <<<"$w" | head -1); wc_=$(printf '%s' "${w%|*}" | wc -c); ws=${w##*|}
    ct=$(grep -o '<title>[^<]*</title>' <<<"$c" | head -1); cc_=$(printf '%s' "${c%|*}" | wc -c); cs=${c##*|}
    if [ "$wt" != "$ct" ] || [ "$ws" != "$cs" ]; then
      bad[$path]="round $r: worker[$ws $wc_ $wt] != r-cycle[$cs $cc_ $ct]"
    fi
    # Size drift within worker mode is the WordPress failure shape.
    key="size$path"; prev=${bad[$key]:-}
    if [ -n "$prev" ] && [ "$prev" != "$wc_" ]; then bad["DRIFT$path"]="worker size moved $prev -> $wc_ by round $r"; fi
    bad[$key]=$wc_
  done
done
fail=0
for k in "${!bad[@]}"; do
  case "$k" in size*) continue;; esac
  echo "  MISMATCH $k -> ${bad[$k]}"; fail=1
done
[ $fail -eq 0 ] && echo "  worker matched request-cycle on every URL, all 12 rounds, no size drift"

echo
echo "=== boot count: distinct boot ids over 20 requests (4 children) ==="
for _ in $(seq 20); do curl -s -m 60 -D - -o /dev/null http://127.0.0.1:18260/ | awk -F': ' '/[Xx]-[Pp]hrust-[Bb]oot/{print $2}'; done | tr -d '\r' | sort -u | wc -l

echo
echo "=== throughput, rotated ==="
rps() { ./bench/bin/oha -z 10s -c 8 --no-tui "http://127.0.0.1:$1/" 2>/dev/null | awk '/Requests\/sec/ {print $2}'; }
for p in 18260 18261; do ./bench/bin/oha -z 8s -c 8 --no-tui "http://127.0.0.1:$p/" >/dev/null 2>&1; done
printf "  %-7s %18s %18s\n" round worker-rollback request-cycle
for r in 1 2 3 4; do
  if [ $((r % 2)) -eq 0 ]; then a=$(rps 18260); b=$(rps 18261); else b=$(rps 18261); a=$(rps 18260); fi
  printf "  %-7s %18s %18s\n" "$r" "$a" "$b"
done
