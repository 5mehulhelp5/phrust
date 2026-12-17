#!/usr/bin/env bash
# With --candidate, serve only the new package on loopback in each container.
# Without arguments, test the published installer on phrust.dev.
set -euo pipefail
cd "$(dirname "$0")/../.."
image="phrust-installer-test:$$"
work=$(mktemp -d)
trap 'rm -r -- "$work"; docker image rm "$image" >/dev/null 2>&1 || true' EXIT
args=()
if [[ $# == 2 && $1 == --candidate ]]; then
    python3 website/tests/candidate.py "$2" > "$work/install.sh"
    cp "$2" "$work/"
    chmod 755 "$work"
    chmod 644 "$work"/*
    args=(--network none -v "$work:/release:ro" -e CANDIDATE=1)
elif [[ $# != 0 ]]; then
    echo "Usage: bash website/tests/install.sh [--candidate ARCHIVE]" >&2
    exit 2
fi
docker build --build-arg "BASE=${BASE:-debian:bookworm-slim}" -t "$image" - <<'DOCKER'
ARG BASE
FROM ${BASE}
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends curl ca-certificates openssl
DOCKER

for uid in 0 10001; do
    docker run --rm --init -i --cpus=1 --memory=128m --memory-swap=128m \
        --pids-limit=64 -u "$uid:$uid" -e HOME=/tmp/user "${args[@]}" "$image" sh -es <<'TEST'
for cmd in php phrust rustc cargo; do
    if command -v "$cmd"; then exit 1; fi
done
mkdir -p "$HOME/demo/public"
cd "$HOME/demo"
bin="$HOME/.local/bin"
if [ "$(id -u)" = 0 ]; then bin=/usr/local/bin; fi
installer=https://phrust.dev/install.sh
if [ "${CANDIDATE:-}" = 1 ]; then
    export CURL_CA_BUNDLE=/tmp/local.crt
    openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=127.0.0.1' \
        -addext 'subjectAltName=IP:127.0.0.1' -keyout /tmp/local.key -out "$CURL_CA_BUNDLE" 2>/dev/null
    (cd /release && exec openssl s_server -quiet -WWW -accept 127.0.0.1:18443 \
        -cert "$CURL_CA_BUNDLE" -key /tmp/local.key </dev/null) &
    installer=https://127.0.0.1:18443/install.sh
    curl --retry 5 --retry-connrefused --retry-delay 1 -fsS "$installer" -o install.sh
    cmp /release/install.sh install.sh
    # A bad digest must fail before the first installation.
    sed "s/^    digest=.*/    digest='0000000000000000000000000000000000000000000000000000000000000000'/" install.sh > bad.sh
    if sh bad.sh >bad.log 2>&1; then exit 1; fi
    grep -q 'did not match the published SHA-256' bad.log
    test ! -e "$bin/phrust"
fi
curl -fsSL "$installer" | sh
export PATH="$bin:$PATH"
test "$(command -v phrust)" = "$bin/phrust"
version=$(phrust --version)
installed=$(stat -c '%i %Y' "$bin/phrust")
curl -fsSL "$installer" -o install.sh
sh install.sh
test "$(stat -c '%i %Y' "$bin/phrust")" = "$installed"
mkdir "test bin"
echo existing > "test bin/phrust"
if BIN_DIR="$PWD/test bin" sh install.sh > conflict.log 2>&1; then exit 1; fi
grep -q 'Existing file left intact' conflict.log
test "$(cat "test bin/phrust")" = existing
cat > public/index.php <<'PHP'
<?php echo 'phrust ', phpversion('phrust'), ' PHP ', PHP_VERSION, ' ZTS ', PHP_ZTS;
PHP
cat > worker.php <<'PHP'
<?php
$visits = 0;
while (phrust_handle_request(static function () use (&$visits) {
    echo 'worker ', ++$visits;
})) {}
PHP
phrust init .
test -s phrust.toml
start() {
    phrust serve --config phrust.toml --status-listen 127.0.0.1:9090 "$@" &
    pid=$!
    trap 'kill -TERM "$pid"' EXIT
    test "$(curl -fs --retry 5 --retry-connrefused --retry-delay 1 http://127.0.0.1:9090/ready)" = ready
}
stop() {
    kill -TERM "$pid"
    wait "$pid"
    trap - EXIT
}
start
response=$(curl -fsS http://127.0.0.1:8080/)
echo "$response"
case "$response" in "$version PHP 8.5."*" ZTS 1") ;; *) exit 1 ;; esac
stop
for option in '' '--in-process'; do
    start --mode worker --worker worker.php --children 1 $option
    curl -fsSI http://127.0.0.1:8080/ -o /dev/null
    for i in 2 3 4; do
        test "$(curl -fsS http://127.0.0.1:8080/)" = "worker $i"
    done
    stop
done
echo "Installer and PHP lifecycle checks passed for UID $(id -u)"
TEST
done
