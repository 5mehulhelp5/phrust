#!/bin/bash
# Does the container-rollback worker decay? 10 consecutive rounds, watching
# throughput and the worker tree's RSS together.
set -u
PUB=/work/apps/magento/pub
cleanup() { pkill -9 -f "target/release/phrust" 2>/dev/null; }
trap cleanup EXIT; cleanup; sleep 1

MODE=${MODE:-worker}
if [ "$MODE" = worker ]; then
  EXTRA=(--worker $PUB/phrust-worker-spike.php --mode worker)
else
  EXTRA=(--mode request-cycle)
fi

./target/release/phrust serve --listen 127.0.0.1:18262 --docroot $PUB --children 4 "${EXTRA[@]}" >/dev/null 2>&1 &
for _ in $(seq 240); do
  [ "$(curl -s -m 60 -o /dev/null -w '%{http_code}' http://127.0.0.1:18262/)" = 200 ] && break
  sleep 1
done

rss() {
python3 - <<'PY'
import os
total = 0
for pid in os.listdir("/proc"):
    if not pid.isdigit(): continue
    try:
        argv = open(f"/proc/{pid}/cmdline","rb").read().split(b"\0")
        if not (argv and argv[0].endswith(b"phrust")): continue
        roll = open(f"/proc/{pid}/smaps_rollup").read()
    except OSError: continue
    total += sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Rss:"))
print(total // 1024)
PY
}

./bench/bin/oha -z 10s -c 8 --no-tui http://127.0.0.1:18262/ >/dev/null 2>&1
echo "=== $MODE: 10 consecutive rounds, no rotation (looking for a trend, not a comparison) ==="
printf "  %-6s %12s %10s\n" round req/s "RSS MB"
for r in $(seq 10); do
  v=$(./bench/bin/oha -z 10s -c 8 --no-tui http://127.0.0.1:18262/ 2>/dev/null | awk '/Requests\/sec/ {print $2}')
  printf "  %-6s %12s %10s\n" "$r" "$v" "$(rss)"
done
