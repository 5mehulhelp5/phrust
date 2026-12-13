#!/usr/bin/env bash
# Preview from any directory in a checkout. Only the PHP site and server
# executable are mounted while serving. Re-run to reload worker bootstrap code.
set -euo pipefail

site="$(cd "$(dirname "$0")" && pwd)"
repo="$(dirname "$site")"
port=${PORT:-8197}
image=phrust-dev
binary=target/release/phrust
flags=()
if [[ ${ZTS:-0} == 1 ]]; then
    image=phrust-dev-zts
    binary=target/zts/release/phrust
    flags+=(--in-process)
fi
if ! docker image inspect "$image" >/dev/null 2>&1; then
    docker build -t phrust-dev -f "$repo/docker/Dockerfile" "$repo/docker"
    if [[ "$image" == phrust-dev-zts ]]; then
        docker build -t "$image" -f "$repo/docker/Dockerfile.zts" "$repo/docker"
    fi
fi
if [[ ! -x "$repo/$binary" || ${REBUILD:-0} == 1 ]]; then
    docker run --rm --init -u "$(id -u):$(id -g)" -v "$repo:/work" "$image" \
        cargo build --locked --release -p phrust
fi

echo "Phrust website at http://127.0.0.1:$port"
exec docker run --rm --init -u "$(id -u):$(id -g)" \
    -v "$site:/work/website:ro" -v "$repo/$binary:/work/phrust:ro" \
    -w /work/website -p "127.0.0.1:$port:8080" "$image" \
    /work/phrust serve --config phrust.toml --listen 0.0.0.0:8080 "${flags[@]}"
