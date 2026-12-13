#!/bin/bash
# Run from a Linux x86-64 checkout with Docker, Rust and Python 3.11+.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT
out="$PWD/target/website-release"
mkdir -p "$out"
curl -fsSL --proto '=https' --proto-redir '=https' \
    https://www.php.net/distributions/php-8.5.13.tar.xz -o "$work/php-8.5.13.tar.xz"
docker build -t phrust-release-builder -f website/deploy/Dockerfile.release "$work"
cargo fetch --locked --target x86_64-unknown-linux-gnu
docker run --rm --init --network none -u "$(id -u):$(id -g)" \
    -v "$PWD:/work:ro" -v "$out:/dist" \
    -v "$(rustc --print sysroot):/opt/rust:ro" -v "${CARGO_HOME:-$HOME/.cargo}/registry:/tmp/cargo/registry:ro" \
    -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR=/dist/target -e HOME=/tmp/user \
    phrust-release-builder bash website/deploy/compile-release.sh
python3 website/deploy/pack-release.py "$out"
