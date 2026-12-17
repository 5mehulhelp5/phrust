#!/usr/bin/env bash
# Run from the repository root after website/deploy/build-release.sh.
set -euo pipefail
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
out="$PWD/target/website-release"
candidate="$out/phrust"
test "$("$candidate" --version)" = "phrust $version"
build=$(sha256sum "$candidate" | cut -c1-12)
archive="$out/$version/phrust-$version-linux-x86_64-$build.tar.gz"
python3 website/tests/candidate.py "$archive" >/dev/null

# Always check the executable we will actually distribute.
mkdir -p target/verified/{previous,candidate}
tar -xzf "$archive" -C target/verified/candidate phrust
bin="$PWD/target/verified/candidate/phrust"
cmp "$candidate" "$bin"
cp "$archive" "$archive.sha256" target/verified/
bash website/tests/install.sh --candidate "$archive"

# Pin the last published binary independently of the candidate's installer.
previous=target/verified/previous
curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --max-time 120 \
    https://phrust.dev/releases/1.0.0-rc1/phrust-1.0.0-rc1-linux-x86_64-0d5a44b19a64.tar.gz \
    -o "$previous/rc1.tar.gz"
echo "5691920522c2e0adf5f0273c024ae05d13228cc969334c6e91787e8804822864  $previous/rc1.tar.gz" | sha256sum -c -
tar -xzf "$previous/rc1.tar.gz" -C "$previous" phrust
test "$("$previous/phrust" --version)" = 'phrust 1.0.0-rc1'
python3 -B tests/rollback.py "$previous/phrust" "$bin"
python3 -B tests/production.py "$bin"
python3 -B tests/php_ini.py "$bin" --in-process
