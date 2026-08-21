#!/bin/bash
# Which directive in the tuned ini costs FrankenPHP? One server, one variable.
set -u
PUB=/work/apps/magento/pub
B=/tmp/fp-bisect
rm -rf $B; mkdir -p $B
cleanup() { pkill -9 -f frankenphp 2>/dev/null; }
trap cleanup EXIT; cleanup; sleep 1

cat > $B/Caddyfile <<EOF
{
	auto_https off
	admin off
	frankenphp { num_threads 4 }
}
:18251 {
	root $PUB
	php_server
}
EOF

variant() { # name  ini-body
  mkdir -p $B/$1
  printf '%s\n' "$2" > $B/$1/zz.ini
}

variant native   "memory_limit=2G"
variant tuned    "memory_limit=2G
opcache.enable=1
opcache.memory_consumption=512
opcache.max_accelerated_files=60000
opcache.validate_timestamps=0
opcache.interned_strings_buffer=32
opcache.jit_buffer_size=64M"
variant vt_only  "memory_limit=2G
opcache.enable=1
opcache.memory_consumption=512
opcache.max_accelerated_files=60000
opcache.validate_timestamps=1
opcache.interned_strings_buffer=32
opcache.jit_buffer_size=64M"
variant nojitbuf "memory_limit=2G
opcache.enable=1
opcache.memory_consumption=512
opcache.max_accelerated_files=60000
opcache.validate_timestamps=0
opcache.interned_strings_buffer=32"

NAMES="native tuned vt_only nojitbuf"
declare -A got
echo "=== FrankenPHP only, one ini variable at a time, oha -c 8 -z 10s ==="
for r in 1 2; do
  for n in $NAMES; do
    PHP_INI_SCAN_DIR=$B/$n ./bench/bin/frankenphp run --config $B/Caddyfile >/dev/null 2>&1 &
    for _ in $(seq 120); do
      [ "$(curl -s -m 60 -o /dev/null -w '%{http_code}' http://127.0.0.1:18251/)" = 200 ] && break
      sleep 1
    done
    ./bench/bin/oha -z 8s -c 8 --no-tui http://127.0.0.1:18251/ >/dev/null 2>&1
    got[$n]=$(./bench/bin/oha -z 10s -c 8 --no-tui http://127.0.0.1:18251/ 2>/dev/null | awk '/Requests\/sec/ {print $2}')
    pkill -9 -f frankenphp 2>/dev/null; sleep 2
  done
  printf "  round %s:" "$r"
  for n in $NAMES; do printf " %s=%s" "$n" "${got[$n]}"; done
  echo
done
