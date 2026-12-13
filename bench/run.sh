#!/bin/bash
# Head-to-head: nginx + php-fpm against phrust, same Magento, same worker count.
set -u
source "$(dirname "${BASH_SOURCE[0]}")/children.sh"
mkdir -p /tmp/nginx /tmp/fpm
URL_FPM=http://localhost:8090/
URL_PHR=http://localhost:8097/
N=300
C=4

mem() {   # $1 = "fpm" | "phrust"
python3 - "$1" <<'PY'
import os, sys
kind = sys.argv[1]
rows = []
for pid in os.listdir("/proc"):
    if not pid.isdigit():
        continue
    try:
        raw = open(f"/proc/{pid}/cmdline", "rb").read()
        argv = raw.split(b"\0")
        if kind == "fpm":
            match = b"php-fpm" in raw and b"pool www" in raw
        else:
            match = len(argv) > 1 and argv[0].endswith(b"phrust") and argv[1] == b"zygote"
        if not match:
            continue
        roll = open(f"/proc/{pid}/smaps_rollup").read()
    except OSError:
        continue
    rss = sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Rss:"))
    pss = sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Pss:"))
    if rss:
        rows.append((rss, pss))
R = sum(r for r, _ in rows); P = sum(p for _, p in rows)
share = 100 * (1 - P / R) if R else 0
print(f"{len(rows)}|{R/1024:.0f}|{P/1024:.0f}|{share:.1f}")
PY
}

run_ab() {  # $1 = url, $2 = label, $3 = mem kind
  for i in $(seq 1 20); do curl -s -o /dev/null "$1"; done
  local out; out=$(ab -k -q -c $C -n $N "$1" 2>&1)
  local rps p50 p95 p99 failed
  rps=$(awk '/Requests per second/{print $4}' <<<"$out")
  p50=$(awk '/^  50%/{print $2}' <<<"$out")
  p95=$(awk '/^  95%/{print $2}' <<<"$out")
  p99=$(awk '/^  99%/{print $2}' <<<"$out")
  failed=$(awk '/Failed requests/{print $3}' <<<"$out")
  local m; m=$(mem "$3")
  printf "  %-34s %8s %6s %6s %6s %8s  %5s procs  %5s MB RSS  %5s MB PSS  %5s%%\n" \
    "$2" "$rps" "$p50" "$p95" "$p99" "$failed" \
    "$(cut -d'|' -f1 <<<"$m")" "$(cut -d'|' -f2 <<<"$m")" "$(cut -d'|' -f3 <<<"$m")" "$(cut -d'|' -f4 <<<"$m")"
}

echo "MAGENTO 2.4-develop · 222 modules · DI compiled · opcache warm · 4 workers · ab -k -c$C -n$N"
printf "  %-34s %8s %6s %6s %6s %8s\n" "" "req/s" "p50ms" "p95ms" "p99ms" "failed"

# ── nginx + php-fpm ───────────────────────────────────────────────
php-fpm -y /work/bench/php-fpm.conf >/tmp/fpm/out.log 2>&1 &
nginx -p /tmp/nginx -c /work/bench/nginx.conf >/tmp/nginx/out.log 2>&1 &
for i in $(seq 1 100); do curl -sf -o /dev/null $URL_FPM && break; sleep 0.3; done
if ! curl -sf -o /dev/null $URL_FPM; then echo "  nginx+fpm did not come up"; tail -5 /tmp/nginx/error.log /tmp/fpm/error.log; else
  run_ab $URL_FPM "nginx + php-fpm" fpm
fi

# ── phrust, cold ──────────────────────────────────────────────────
target/release/phrust serve --listen 0.0.0.0:8097 --docroot apps/magento/pub \
  --mode fork-per-request --children 4 --requests-per-child 1 >/dev/null 2>&1 &
phrust_pid=$!
for i in $(seq 1 200); do curl -sf -o /dev/null $URL_PHR && break; sleep 0.5; done
run_ab $URL_PHR "phrust (cold, fork per request)" phrust
stop_benchmark_jobs "$phrust_pid"; sleep 2

# ── phrust, warm ──────────────────────────────────────────────────
target/release/phrust serve --listen 0.0.0.0:8097 --docroot apps/magento/pub --index index-warm.php \
  --boot apps/magento/phrust-boot.php --mode fork-per-request --children 4 --requests-per-child 1 >/dev/null 2>&1 &
phrust_pid=$!
for i in $(seq 1 200); do curl -sf -o /dev/null $URL_PHR && break; sleep 0.5; done
run_ab $URL_PHR "phrust (warm zygote)" phrust
stop_benchmark_jobs "$phrust_pid"

echo
echo "  sanity: fpm bytes=$(curl -s -o /dev/null -w %{size_download} $URL_FPM) code=$(curl -s -o /dev/null -w %{http_code} $URL_FPM)"
stop_benchmark_jobs
