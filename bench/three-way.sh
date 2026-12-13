#!/bin/bash
# nginx+php-fpm vs FrankenPHP vs phrust, same Magento, 4 workers each.
set -u
source "$(dirname "${BASH_SOURCE[0]}")/children.sh"
mkdir -p /tmp/nginx /tmp/fpm
N=400; C=4; REPS=3

mem() {
python3 - "$1" <<'PY'
import os, sys
kind = sys.argv[1]
rows = []
for pid in os.listdir("/proc"):
    if not pid.isdigit(): continue
    try:
        raw = open(f"/proc/{pid}/cmdline", "rb").read()
        argv = raw.split(b"\0")
        if kind == "fpm":     m = b"php-fpm" in raw and b"pool www" in raw
        elif kind == "franken": m = argv and argv[0].endswith(b"frankenphp")
        else: m = len(argv) > 1 and argv[0].endswith(b"phrust") and argv[1] == b"zygote"
        if not m: continue
        roll = open(f"/proc/{pid}/smaps_rollup").read()
    except OSError: continue
    rss = sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Rss:"))
    pss = sum(int(l.split()[1]) for l in roll.splitlines() if l.startswith("Pss:"))
    if rss: rows.append((rss, pss))
R = sum(r for r,_ in rows); P = sum(p for _,p in rows)
print(f"{len(rows)}|{R//1024}|{P//1024}")
PY
}

bench() { # label url memkind
  for i in $(seq 1 20); do curl -s -o /dev/null "$2"; done
  local rps=() p50=() p99=()
  for r in $(seq 1 $REPS); do
    local out; out=$(ab -k -q -c $C -n $N "$2" 2>&1)
    rps+=("$(awk '/Requests per second/{print $4}' <<<"$out")")
    p50+=("$(awk '/^  50%/{print $2}' <<<"$out")")
    p99+=("$(awk '/^  99%/{print $2}' <<<"$out")")
  done
  local m; m=$(mem "$3")
  python3 -c "
import sys, statistics
label, rps, p50, p99, m, code = sys.argv[1:7]
rps=[float(x) for x in rps.split()]; p50=[float(x) for x in p50.split()]; p99=[float(x) for x in p99.split()]
procs, R, P = m.split('|')
print(f'  {label:<24} {statistics.median(rps):7.0f} req/s   p50 {statistics.median(p50):3.0f}   p99 {statistics.median(p99):3.0f}   {procs:>2} proc  {R:>4} MB RSS  {P:>4} MB PSS   HTTP {code}   runs: {\" \".join(f\"{x:.0f}\" for x in rps)}')
" "$1" "${rps[*]}" "${p50[*]}" "${p99[*]}" "$m" "$(curl -s -o /dev/null -w %{http_code} "$2")"
}

echo "MAGENTO 2.4-develop · 222 modules · DI compiled · PHP 8.5.9 everywhere · 4 workers · ab -k -c$C -n$N × $REPS"
echo

php-fpm -y /work/bench/php-fpm.conf >/dev/null 2>&1 &
nginx -p /tmp/nginx -c /work/bench/nginx.conf >/dev/null 2>&1 &
for i in $(seq 1 100); do curl -sf -o /dev/null http://localhost:8090/ && break; sleep 0.3; done
bench "nginx + php-fpm" http://localhost:8090/ fpm
stop_benchmark_jobs; sleep 2

PHP_INI_SCAN_DIR=/work/bench/frankenphp bench/bin/frankenphp run --config /work/bench/frankenphp/Caddyfile >/dev/null 2>&1 &
for i in $(seq 1 120); do curl -sf -o /dev/null http://localhost:8099/ && break; sleep 0.5; done
bench "FrankenPHP (classic)" http://localhost:8099/ franken
stop_benchmark_jobs; sleep 2

target/release/phrust serve --listen 0.0.0.0:8097 --docroot apps/magento/pub \
  --children 4 --mode worker --requests-per-child 0 >/dev/null 2>&1 &
for i in $(seq 1 200); do curl -sf -o /dev/null http://localhost:8097/ && break; sleep 0.5; done
bench "phrust (worker mode)" http://localhost:8097/ phrust
stop_benchmark_jobs; sleep 2

target/release/phrust serve --listen 0.0.0.0:8097 --docroot apps/magento/pub \
  --children 4 --mode fork-per-request --requests-per-child 1 >/dev/null 2>&1 &
for i in $(seq 1 200); do curl -sf -o /dev/null http://localhost:8097/ && break; sleep 0.5; done
bench "phrust (fork per request)" http://localhost:8097/ phrust
stop_benchmark_jobs
