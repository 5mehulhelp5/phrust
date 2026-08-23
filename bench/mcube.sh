#!/bin/bash
# What a resident Magento worker is worth on phrust.
#
# mcube (qoliber, private) is a resident-worker architecture for Magento. It
# runs on phrust unmodified through docs/fixtures/mcube/phrust-worker.php, so
# this compares the two modes on ONE application and one machine:
#
#   worker        - mcube resident, Magento booted once per child
#   request-cycle - pub/index.php, Magento booted per request (php-fpm's model)
#
# Run it inside a container that can reach the store's database and search, with
# the store mounted and MCUBE_ROOT pointing at it. See docs/worker-mode.md.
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
ROUNDS=${ROUNDS:-6}
C=${C:-8}
REQ=${REQ:-/}
MIN_BYTES=${MIN_BYTES:-50000}

cleanup() {
  pkill -9 -f "target/release/phrust" 2>/dev/null
  pkill -9 -f "php-fpm" 2>/dev/null
  pkill -9 -f "nginx" 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT; cleanup; sleep 1

# The store redirects http to its secure base URL, so every request has to
# arrive looking like the one the store expects. Both servers get the same two
# headers, which is what makes this a comparison of servers.
CURL_H=(-H "Host: $HOSTHDR" -H "X-Forwarded-Proto: https")
OHA_H=(-H "Host: $HOSTHDR" -H "X-Forwarded-Proto: https")

./target/release/phrust serve --listen 127.0.0.1:18290 \
  --worker /work/docs/fixtures/mcube/phrust-worker.php \
  --docroot "$PUB" --index mcube.php --children 4 --mode worker >/dev/null 2>&1 &

./target/release/phrust serve --listen 127.0.0.1:18291 \
  --docroot "$PUB" --index index.php --children 4 --mode request-cycle >/dev/null 2>&1 &

# nginx + php-fpm, because that is what the shop runs today. It is in the same
# position as request-cycle — Magento's bootstrap on every request — so this is
# the number the resident worker has to be compared against to mean anything to
# an operator.
B=/tmp/mcube-bench; rm -rf $B; mkdir -p $B/nginx $B/fpm
cat > $B/php-fpm.conf <<EOF
[global]
pid = $B/fpm/php-fpm.pid
error_log = $B/fpm/error.log
daemonize = no
[www]
listen = 127.0.0.1:9020
listen.backlog = 511
pm = static
pm.max_children = 4
catch_workers_output = yes
clear_env = no
EOF
cat > $B/nginx.conf <<EOF
worker_processes 1;
daemon off;
error_log $B/nginx/error.log warn;
pid $B/nginx/nginx.pid;
events { worker_connections 1024; }
http {
    include /etc/nginx/mime.types;
    access_log off;
    sendfile on;
    keepalive_timeout 65;
    client_body_temp_path $B/nginx/body;
    proxy_temp_path       $B/nginx/proxy;
    fastcgi_temp_path     $B/nginx/fastcgi;
    uwsgi_temp_path       $B/nginx/uwsgi;
    scgi_temp_path        $B/nginx/scgi;
    upstream fpm { server 127.0.0.1:9020; }
    server {
        listen 18292;
        root $PUB;
        index index.php;
        location / { try_files \$uri \$uri/ /index.php\$is_args\$args; }
        location ~ ^/(static|media)/ { try_files \$uri \$uri/ /get.php\$is_args\$args; }
        location ~ \.php\$ {
            fastcgi_pass fpm;
            fastcgi_index index.php;
            fastcgi_param SCRIPT_FILENAME \$document_root\$fastcgi_script_name;
            fastcgi_read_timeout 600;
            fastcgi_buffers 16 16k;
            fastcgi_buffer_size 32k;
            include /etc/nginx/fastcgi_params;
        }
    }
}
EOF
php-fpm -y $B/php-fpm.conf >/dev/null 2>&1 &
nginx -p $B/nginx -c $B/nginx.conf >/dev/null 2>&1 &

PORTS=(18290 18291 18292)
for p in "${PORTS[@]}"; do
  for _ in $(seq 240); do
    code=$(curl -s -m 90 "${CURL_H[@]}" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$p$REQ" 2>/dev/null)
    [ "$code" = 200 ] && break
    sleep 1
  done
done

# Abort rather than report. A server quietly returning a redirect or an error
# page is faster at returning those, and the number would mean nothing.
echo "=== doing the same work? ==="
for p in "${PORTS[@]}"; do
  code=$(curl -s -m 90 "${CURL_H[@]}" -o /tmp/mc-$p.html -w '%{http_code}' "http://127.0.0.1:$p$REQ")
  bytes=$(wc -c < /tmp/mc-$p.html)
  title=$(grep -o '<title>[^<]*</title>' /tmp/mc-$p.html | head -1 | sed 's/<[^>]*>//g')
  printf "  :%s  HTTP %s  %s bytes  %s\n" "$p" "$code" "$bytes" "$title"
  if [ "$code" != 200 ] || [ "$bytes" -lt "$MIN_BYTES" ]; then
    echo "  ABORT: :$p served HTTP $code / $bytes bytes, under the $MIN_BYTES floor."
    exit 1
  fi
done

echo "=== isolation, before believing any speed number ==="
echo "  worker unreset: $(curl -s -m 90 "${CURL_H[@]}" -D - -o /dev/null http://127.0.0.1:18290$REQ | awk -F': ' '/[Xx]-[Mm]cube-unreset/{print $2}' | tr -d '\r')  (healthy is 0)"

rps() {
  ./bench/bin/oha -z 12s -c "$C" --no-tui "${OHA_H[@]}" "http://127.0.0.1:$1$REQ" 2>/dev/null |
    awk '/Requests\/sec/ {print $2}'
}
for _ in 1 2; do
  for p in "${PORTS[@]}"; do
    ./bench/bin/oha -z 8s -c "$C" --no-tui "${OHA_H[@]}" "http://127.0.0.1:$p$REQ" >/dev/null 2>&1
  done
done

echo
echo "=== mcube on phrust: resident worker against request-cycle, $REQ ==="
printf "  %-7s %18s %18s %18s\n" round "worker (mcube)" "request-cycle" "nginx+php-fpm"
declare -A got
for r in $(seq "$ROUNDS"); do
  # Rotate which server is measured first: this machine's cores swing under
  # sustained load and whoever goes first gets the cool CPU.
  off=$(( (r - 1) % 3 ))
  for k in 0 1 2; do
    p=${PORTS[$(( (off + k) % 3 ))]}
    got[$p]=$(rps "$p")
  done
  printf "  %-7s %18s %18s %18s\n" "$r" "${got[18290]}" "${got[18291]}" "${got[18292]}"
done
