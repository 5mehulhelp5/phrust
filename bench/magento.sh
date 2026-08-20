#!/bin/bash
# Magento 2.4, sample data, production mode, full page cache DISABLED — so every
# request renders. phrust request-cycle against FrankenPHP classic: Magento has
# no worker recipe in either server, so these are the modes it can actually use.
set -u
PUB=/work/apps/magento/pub
WORKERS=${WORKERS:-4}
ROUNDS=${ROUNDS:-4}
C=${C:-8}
REQ=${REQ:-/}
cleanup() { pkill -9 -f "target/release/phrust" 2>/dev/null; pkill -9 -f frankenphp 2>/dev/null; }
trap cleanup EXIT; cleanup; sleep 1

mkdir -p /tmp/fp
cat > /tmp/fp/mage.Caddyfile <<EOF
{
	auto_https off
	admin off
	frankenphp {
		num_threads $WORKERS
	}
}
:18251 {
	root $PUB
	php_server
}
EOF

./target/release/phrust serve --listen 127.0.0.1:18250 --docroot $PUB \
  --mode request-cycle --children $WORKERS >/dev/null 2>&1 &
./bench/bin/frankenphp run --config /tmp/fp/mage.Caddyfile >/dev/null 2>&1 &

for p in 18250 18251; do
  for _ in $(seq 200); do
    [ "$(curl -s -m 60 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$p$REQ")" = 200 ] && break
    sleep 1
  done
done
echo "ready: phrust=$(curl -s -m 60 -o /dev/null -w '%{http_code}' http://127.0.0.1:18250$REQ) frankenphp=$(curl -s -m 60 -o /dev/null -w '%{http_code}' http://127.0.0.1:18251$REQ)"

rps() { ./bench/bin/oha -z 12s -c "$C" --no-tui "http://127.0.0.1:$1$REQ" 2>/dev/null | awk '/Requests\/sec/ {print $2}'; }
for _ in 1 2; do for p in 18250 18251; do ./bench/bin/oha -z 8s -c $C --no-tui "http://127.0.0.1:$p$REQ" >/dev/null 2>&1; done; done

echo "=== Magento $REQ — production, FPC off, $WORKERS workers each, oha -c $C ==="
printf "  %-8s %16s %16s\n" round "phrust r-cycle" "frankenphp cls"
for r in $(seq $ROUNDS); do
  # Rotate: this machine's clocks drift under load and whoever goes first wins.
  if [ $((r % 2)) -eq 0 ]; then a=$(rps 18250); b=$(rps 18251); else b=$(rps 18251); a=$(rps 18250); fi
  printf "  %-8s %16s %16s\n" "$r" "$a" "$b"
done
