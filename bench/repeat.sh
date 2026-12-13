#!/bin/bash
# Three repetitions of each configuration. One 300-request run has proved
# unreliable enough to reverse a conclusion twice, so report medians.
set -u
source "$(dirname "${BASH_SOURCE[0]}")/children.sh"
mkdir -p /tmp/nginx /tmp/fpm
N=400; C=4; REPS=3

measure() { # url -> "rps p50 p99"
  for i in $(seq 1 15); do curl -s -o /dev/null "$1"; done
  local out; out=$(ab -k -q -c $C -n $N "$1" 2>&1)
  echo "$(awk '/Requests per second/{print $4}' <<<"$out") $(awk '/^  50%/{print $2}' <<<"$out") $(awk '/^  99%/{print $2}' <<<"$out")"
}
report() { # label, then samples on stdin
  python3 -c "
import sys,statistics
label=sys.argv[1]
rows=[l.split() for l in sys.stdin if l.strip()]
rps=[float(r[0]) for r in rows]; p50=[float(r[1]) for r in rows]; p99=[float(r[2]) for r in rows]
print(f'  {label:<32} {statistics.median(rps):7.0f} req/s   p50 {statistics.median(p50):3.0f} ms   p99 {statistics.median(p99):3.0f} ms   (runs: {\" \".join(f\"{r:.0f}\" for r in rps)})')
" "$1"
}

php-fpm -y /work/bench/php-fpm.conf >/tmp/fpm/out.log 2>&1 &
nginx -p /tmp/nginx -c /work/bench/nginx.conf >/tmp/nginx/out.log 2>&1 &
for i in $(seq 1 100); do curl -sf -o /dev/null http://localhost:8090/ && break; sleep 0.3; done
{ for r in $(seq 1 $REPS); do measure http://localhost:8090/; done; } | report "nginx + php-fpm"

target/release/phrust serve --listen 0.0.0.0:8097 --docroot apps/magento/pub \
  --mode fork-per-request --children 4 --requests-per-child 1 >/dev/null 2>&1 &
phrust_pid=$!
for i in $(seq 1 200); do curl -sf -o /dev/null http://localhost:8097/ && break; sleep 0.5; done
{ for r in $(seq 1 $REPS); do measure http://localhost:8097/; done; } | report "phrust cold"
stop_benchmark_jobs "$phrust_pid"; sleep 2

target/release/phrust serve --listen 0.0.0.0:8097 --docroot apps/magento/pub --index index-warm.php \
  --boot apps/magento/phrust-boot.php --mode fork-per-request --children 4 --requests-per-child 1 >/dev/null 2>&1 &
phrust_pid=$!
for i in $(seq 1 200); do curl -sf -o /dev/null http://localhost:8097/ && break; sleep 0.5; done
{ for r in $(seq 1 $REPS); do measure http://localhost:8097/; done; } | report "phrust warm"
stop_benchmark_jobs "$phrust_pid"

stop_benchmark_jobs
