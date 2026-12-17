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

# Pin published binaries independently of the candidate's installer.
verify_rollback() {
    local version=$1 build=$2 digest=$3
    local previous="target/verified/previous/$version"
    mkdir -p "$previous"
    curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --max-time 120 \
        "https://phrust.dev/releases/$version/phrust-$version-linux-x86_64-$build.tar.gz" \
        -o "$previous/package.tar.gz"
    echo "$digest  $previous/package.tar.gz" | sha256sum -c -
    tar -xzf "$previous/package.tar.gz" -C "$previous" phrust
    test "$("$previous/phrust" --version)" = "phrust $version"
    python3 -B tests/rollback.py "$previous/phrust" "$bin"
}
verify_rollback 1.0.0 fd99c284caec e2fe9fc35a26b06e9793aeb065d9c2b4c849c9708ce3856d91b4208f01fa7de3
verify_rollback 1.0.0-rc1 0d5a44b19a64 5691920522c2e0adf5f0273c024ae05d13228cc969334c6e91787e8804822864
python3 -B tests/production.py "$bin"
python3 -B tests/php_ini.py "$bin" --in-process
