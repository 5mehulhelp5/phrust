#!/bin/bash
# Magento 2.4, sample data, production mode, full page cache DISABLED — so every
# request renders.
#
# Three servers, in the modes Magento can actually use: phrust request-cycle,
# FrankenPHP classic, and nginx + php-fpm. Magento has no worker recipe in any
# of them (see docs/worker-mode.md), so worker mode is not on the table.
#
# nginx + php-fpm is here because it is the stack a Magento shop actually runs.
# Beating FrankenPHP is interesting; beating what the user has today is the
# claim that matters, and for a while this benchmark could not make it.
#
# All three read the SAME ini (below), which the earlier revision of this script
# did not do: phrust ran on the container defaults and FrankenPHP on its own
# bundled ones, so opcache sizing and JIT differed silently between them.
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
PUB=/work/apps/magento/pub
WORKERS=${WORKERS:-4}
ROUNDS=${ROUNDS:-6}
C=${C:-8}
REQ=${REQ:-/}
# JIT=disable makes the comparison apples-to-apples: FrankenPHP's bundled PHP
# reports jit=off even when the ini asks for tracing, so leaving it on gives
# phrust and php-fpm something FrankenPHP cannot have.
JIT=${JIT:-tracing}
# FP_INI=native leaves FrankenPHP on its own bundled ini instead of the shared
# one. A control: if pinning the ini is what makes it slow, that is the harness
# handicapping it, not a result.
FP_INI=${FP_INI:-shared}
BENCH=/tmp/mage-bench

cleanup() {
  pkill -9 -f "target/release/phrust" 2>/dev/null
  pkill -9 -f frankenphp 2>/dev/null
  pkill -9 -f "php-fpm" 2>/dev/null
  pkill -9 -f "nginx" 2>/dev/null
}
trap cleanup EXIT; cleanup; sleep 1

rm -rf $BENCH; mkdir -p $BENCH/conf.d $BENCH/nginx $BENCH/fpm

# --- the one ini every server reads --------------------------------------
# Magento ships ~50,000 PHP files and one page touches nearly 4,000, so the
# stock 10,000-file/128MB opcache is the wrong size and would be thrown away
# wholesale. validate_timestamps=0 is what production means. JIT is on for all
# three or none; it was measured worth +6.2% on this install.
cat > $BENCH/conf.d/zz-bench.ini <<EOF
memory_limit=2G
realpath_cache_size=10M
realpath_cache_ttl=7200
opcache.enable=1
opcache.memory_consumption=512
opcache.max_accelerated_files=60000
opcache.validate_timestamps=0
opcache.save_comments=1
opcache.interned_strings_buffer=32
opcache.jit_buffer_size=64M
opcache.jit=$JIT
EOF

# phrust and php-fpm are the container's PHP, so they keep /etc/php.d for its
# extension loading and take the shared file last. FrankenPHP embeds its own
# PHP and its own extensions, so it gets the shared file alone — loading the
# system's extension .ini files into a different build would not survive.
SYS_SCAN=/etc/php.d:$BENCH/conf.d
FP_SCAN=$BENCH/conf.d

# --- phrust :18250 -------------------------------------------------------
# A config file rather than flags, so the routing fallbacks Magento needs for
# /static/ and /media/ are in place. No [php] ini here: the shared file is the
# single source, or this script would be back to comparing two tunings.
cat > $BENCH/phrust.toml <<EOF
[server]
listen = "127.0.0.1:18250"

[php]
docroot = "$PUB"
index   = "index.php"

[[routing.fallback]]
prefix        = "/static/"
script        = "static.php"
query         = "resource"
strip_version = true

[[routing.fallback]]
prefix = "/media/"
script = "get.php"

[pool]
mode     = "request-cycle"
children = $WORKERS
EOF

# --- FrankenPHP :18251 ---------------------------------------------------
cat > $BENCH/mage.Caddyfile <<EOF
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

# --- nginx + php-fpm :18252 ----------------------------------------------
cat > $BENCH/php-fpm.conf <<EOF
[global]
pid = $BENCH/fpm/php-fpm.pid
error_log = $BENCH/fpm/error.log
daemonize = no

[www]
listen = 127.0.0.1:9010
listen.backlog = 511
pm = static
pm.max_children = $WORKERS
catch_workers_output = yes
clear_env = no
EOF

cat > $BENCH/nginx.conf <<EOF
worker_processes 1;
daemon off;
error_log $BENCH/nginx/error.log warn;
pid $BENCH/nginx/nginx.pid;
events { worker_connections 1024; }
http {
    include /etc/nginx/mime.types;
    default_type application/octet-stream;
    access_log off;
    sendfile on;
    keepalive_timeout 65;
    client_body_temp_path $BENCH/nginx/body;
    proxy_temp_path       $BENCH/nginx/proxy;
    fastcgi_temp_path     $BENCH/nginx/fastcgi;
    uwsgi_temp_path       $BENCH/nginx/uwsgi;
    scgi_temp_path        $BENCH/nginx/scgi;
    upstream fastcgi_backend { server 127.0.0.1:9010; }
    server {
        listen 18252;
        server_name localhost;
        root $PUB;
        index index.php;
        location / { try_files \$uri \$uri/ /index.php\$is_args\$args; }
        location ~ ^/(static|media)/ { try_files \$uri \$uri/ /get.php\$is_args\$args; }
        location ~ \.php\$ {
            fastcgi_pass fastcgi_backend;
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

PHP_INI_SCAN_DIR=$SYS_SCAN ./target/release/phrust serve --config $BENCH/phrust.toml >/dev/null 2>&1 &
if [ "$FP_INI" = native ]; then
  ./bench/bin/frankenphp run --config $BENCH/mage.Caddyfile >/dev/null 2>&1 &
else
  PHP_INI_SCAN_DIR=$FP_SCAN ./bench/bin/frankenphp run --config $BENCH/mage.Caddyfile >/dev/null 2>&1 &
fi
PHP_INI_SCAN_DIR=$SYS_SCAN php-fpm -y $BENCH/php-fpm.conf >/dev/null 2>&1 &
nginx -p $BENCH/nginx -c $BENCH/nginx.conf >/dev/null 2>&1 &

PORTS=(18250 18251 18252)

# A probe that reports the ini each server actually resolved. Trusting the env
# var is how the previous revision ended up comparing two different tunings.
cat > $PUB/phrust-bench-ini.php <<'EOF'
<?php
$st = function_exists('opcache_get_status') ? @opcache_get_status(false) : null;
printf("php=%s ext=%d opcache=%s/%sMB vt=%s jit=%s ostat=%s scripts=%d hits=%d",
    PHP_VERSION,
    count(get_loaded_extensions()),
    ini_get('opcache.enable') ? 'on' : 'OFF',
    ini_get('opcache.memory_consumption'),
    ini_get('opcache.validate_timestamps'),
    ini_get('opcache.jit') ?: 'off',
    $st ? ($st['opcache_enabled'] ? 'on' : 'OFF') : 'n/a',
    $st['opcache_statistics']['num_cached_scripts'] ?? -1,
    $st['opcache_statistics']['hits'] ?? -1);
EOF
trap 'cleanup; rm -f $PUB/phrust-bench-ini.php' EXIT

for p in "${PORTS[@]}"; do
  for _ in $(seq 200); do
    [ "$(curl -s -m 60 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$p$REQ")" = 200 ] && break
    sleep 1
  done
done

# Same work, or the numbers compare nothing. A server that quietly returns a
# short error page under load is faster at returning error pages.
#
# This ABORTS rather than reporting. A sibling script printed its sizes without
# checking them, never got its server ready inside the timeout, and reported 1.2
# million req/s for a Magento page — it was timing an error page. A benchmark
# that cannot tell you it measured nothing will happily tell you anything.
MIN_BYTES=${MIN_BYTES:-50000}
echo "=== doing the same work? ==="
for p in "${PORTS[@]}"; do
  code=$(curl -s -m 60 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$p$REQ")
  bytes=$(curl -s -m 60 "http://127.0.0.1:$p$REQ" | wc -c)
  printf "  :%s  HTTP %s  %s bytes\n" "$p" "$code" "$bytes"
  if [ "$code" != 200 ] || [ "$bytes" -lt "$MIN_BYTES" ]; then
    echo "  ABORT: :$p served HTTP $code / $bytes bytes, under the $MIN_BYTES floor."
    echo "  Refusing to benchmark a server that is not doing the work."
    exit 1
  fi
done
sizes=$(for p in "${PORTS[@]}"; do curl -s -m 60 "http://127.0.0.1:$p$REQ" | wc -c; done | sort -u | wc -l)
if [ "$sizes" -ne 1 ]; then
  echo "  ABORT: the three servers returned different page sizes."
  echo "  They are not doing the same work, so the comparison means nothing."
  exit 1
fi

echo "=== same ini? ==="
for p in "${PORTS[@]}"; do
  printf "  :%s  %s\n" "$p" "$(curl -s -m 60 "http://127.0.0.1:$p/phrust-bench-ini.php")"
done

rps() { ./bench/bin/oha -z 12s -c "$C" --no-tui "http://127.0.0.1:$1$REQ" 2>/dev/null | awk '/Requests\/sec/ {print $2}'; }
for _ in 1 2; do for p in "${PORTS[@]}"; do ./bench/bin/oha -z 8s -c $C --no-tui "http://127.0.0.1:$p$REQ" >/dev/null 2>&1; done; done

echo
echo "=== Magento $REQ — production, FPC off, $WORKERS workers each, oha -c $C ==="
printf "  %-7s %16s %16s %16s\n" round phrust-r-cycle frankenphp-cls nginx+php-fpm
declare -A got
for r in $(seq $ROUNDS); do
  # Rotate which server is measured first. This machine's cores swing
  # 1.9-5.2GHz under sustained load, so whoever gets the cool CPU wins; a fixed
  # order once turned a real 1.8x into a reported 1.0x.
  off=$(( (r - 1) % 3 ))
  for k in 0 1 2; do
    p=${PORTS[$(( (off + k) % 3 ))]}
    got[$p]=$(rps "$p")
  done
  printf "  %-7s %16s %16s %16s\n" "$r" "${got[18250]}" "${got[18251]}" "${got[18252]}"
done
