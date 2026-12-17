#!/usr/bin/env bash
# Requires the packaged binary and Playwright's Chromium.
set -euo pipefail
bin=$(realpath "$1")
cd website
"$bin" serve --config phrust.toml --listen 127.0.0.1:8197 --children 2 &
pid=$!
trap 'kill -TERM "$pid" 2>/dev/null || true' EXIT
url=http://127.0.0.1:8197
curl --retry 5 --retry-connrefused --retry-delay 1 -fsS "$url/" -o /dev/null
kill -0 "$pid"
python3 -B tests/smoke.py "$url"
node tests/browser.cjs "$url"
kill -TERM "$pid"
wait "$pid"
trap - EXIT
