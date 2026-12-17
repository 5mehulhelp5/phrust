#!/usr/bin/env bash
# Build from a committed revision, leaving local changes and the live site alone.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
revision=$(git rev-parse --verify "${1:-HEAD}^{commit}")
staging=$(mktemp -d)
trap 'rm -rf -- "$staging"' EXIT
git archive "$revision:website" public src data views worker.php phrust.toml \
    tools/generate-sitemap.php deploy/Caddyfile | tar -xf - -C "$staging"
cd "$staging"
php tools/generate-sitemap.php >&2
tar -czf - public src data views worker.php phrust.toml deploy/Caddyfile
