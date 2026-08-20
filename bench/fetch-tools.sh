#!/bin/bash
# Downloads the binaries the benchmarks need. They are not committed: together
# they are ~190MB, which does not belong in a git history.
set -eu
cd "$(dirname "$0")/bin" 2>/dev/null || { mkdir -p "$(dirname "$0")/bin"; cd "$(dirname "$0")/bin"; }

if [ ! -x frankenphp ]; then
  echo "fetching frankenphp..."
  curl -sSL -o frankenphp \
    "https://github.com/php/frankenphp/releases/latest/download/frankenphp-linux-x86_64"
  chmod +x frankenphp
fi

# ab is single-threaded and caps around 50k req/s, which silently understates
# any gap between servers. oha drives load from several threads.
if [ ! -x oha ]; then
  echo "fetching oha..."
  curl -sSL -o oha \
    "https://github.com/hatoo/oha/releases/latest/download/oha-linux-amd64"
  chmod +x oha
fi

./frankenphp version | head -1
./oha --version
