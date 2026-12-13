#!/usr/bin/env bash
# Run from the directory containing this file with both servers on PATH.
set -euo pipefail
root=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
pid=
cleanup() {
    if [[ -n "$pid" ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
        pid=
    fi
}
trap 'cleanup; rm -rf -- "$tmp"' EXIT
address=127.0.0.1:18181
url="http://$address/index.php"
request() {
    curl -fsS --noproxy '*' --max-time 3 "$@" "$url"
}
run_case() {
    local mode=$1
    shift
    cd "$root/$1"
    "$@" > "$tmp/server.log" 2>&1 &
    pid=$!
    local first='' second third boot
    for _ in {1..15}; do
        sleep 0.15
        if ! kill -0 "$pid" 2>/dev/null; then break; fi
        if first=$(request -c "$tmp/a" 2>/dev/null); then break; fi
        first=''
    done
    if [[ -z "$first" ]]; then cat "$tmp/server.log" >&2; return 1; fi
    second=$(request)
    third=$(request -b "$tmp/a")
    printf '%-22s A = %s    B = %s    A = %s\n' "$mode" "$first" "$second" "$third"
    boot=${first%% *}
    [[ "$boot" =~ ^[0-9a-f]{8}$ && "$first" == "$boot 1" && "$second" == "$boot 1" && "$third" == "$boot 2" ]]
    cleanup
}
worker=(phrust serve --listen "$address" --docroot . --mode worker --worker index.php --children 1)
run_case 'Phrust process' "${worker[@]}"
run_case 'Phrust in-process' "${worker[@]}" --in-process
run_case 'FrankenPHP' frankenphp php-server --listen "$address" --root . --worker "$root/frankenphp/index.php,1"
