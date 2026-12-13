#!/bin/bash
# How does the server's share of a request change as the application does more?
set -u
source "$(dirname "${BASH_SOURCE[0]}")/children.sh"
mkdir -p /tmp/nginx /tmp/fpm
rm -rf /tmp/phrust-workload

php-fpm -y /work/bench/php-fpm.conf >/dev/null 2>&1 &
nginx -p /tmp/nginx -c /work/bench/workload/nginx.conf >/dev/null 2>&1 &
target/release/phrust serve --listen 0.0.0.0:8093 --docroot bench/workload --children 4 >/dev/null 2>&1 &
for i in $(seq 1 150); do
  curl -sf -o /dev/null "http://localhost:8092/" && curl -sf -o /dev/null "http://localhost:8093/" && break
  sleep 0.5
done

rps() { ab -k -q -c4 -n"$2" "$1" 2>&1 | awk '/Requests per second/{print $4}'; }

printf "  %-34s %11s %11s %8s\n" "workload" "phrust" "nginx+fpm" "ratio"
run() { # label query n
  local label="$1" q="$2" n="$3"
  curl -s -o /dev/null "http://localhost:8093/?$q"; curl -s -o /dev/null "http://localhost:8092/?$q"
  # Interleave three rounds each; report medians.
  local pa=() fa=()
  for r in 1 2 3; do
    pa+=("$(rps "http://localhost:8093/?$q" "$n")")
    fa+=("$(rps "http://localhost:8092/?$q" "$n")")
  done
  python3 -c "
import sys, statistics
label=sys.argv[1]; p=[float(x) for x in sys.argv[2].split()]; f=[float(x) for x in sys.argv[3].split()]
mp, mf = statistics.median(p), statistics.median(f)
print(f'  {label:<34} {mp:8.0f}/s {mf:8.0f}/s {mp/mf:7.2f}x')
" "$label" "${pa[*]}" "${fa[*]}"
}

run "empty (server overhead only)"        ""                     2000
run "cpu only, light"                     "c=20"                  600
run "10 db queries"                       "q=10"                  400
run "10 db + 20 files"                    "q=10&f=20"             400
run "50 db + 50 files + cpu"              "q=50&f=50&c=20"        200
run "same, served from file cache"        "q=50&f=50&c=20&cache=1" 800

stop_benchmark_jobs
