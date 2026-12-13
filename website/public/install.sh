#!/bin/sh
# Install Phrust for Linux x86-64. No sudo, system packages or shell profile edits.
set -eu

fail() {
    printf 'Phrust installation failed. %s\n' "$*" >&2
    exit 1
}

install_phrust() {
    version='1.0.0-rc1'
    digest='5691920522c2e0adf5f0273c024ae05d13228cc969334c6e91787e8804822864'
    url="https://phrust.dev/releases/$version/phrust-$version-linux-x86_64-0d5a44b19a64.tar.gz"
    [ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] ||
        fail 'This release supports Linux x86-64. See https://phrust.dev/docs for other options.'
    for tool in curl sha256sum tar gzip getconf mktemp; do
        command -v "$tool" >/dev/null 2>&1 || fail "Missing command: $tool"
    done
    libc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || fail 'This build requires glibc 2.35 or later.'
    case "$libc" in
        'glibc 2.'*) [ "${libc##*.}" -ge 35 ] || fail "Found $libc. This build requires glibc 2.35 or later." ;;
        *) fail "Unsupported C library: $libc" ;;
    esac

    if [ -n "${BIN_DIR:-}" ]; then
        bin=$BIN_DIR
    elif [ "$(id -u)" = 0 ]; then
        bin=/usr/local/bin
    else
        bin=${HOME:?Set HOME or BIN_DIR}/.local/bin
    fi
    case "$bin" in /*) ;; *) fail 'BIN_DIR must be an absolute path.' ;; esac
    mkdir -p -- "$bin" || fail "Cannot create $bin. Set BIN_DIR to a writable directory."
    dest=$bin/phrust
    [ ! -d "$dest" ] || fail "$dest is a directory."
    [ ! -L "$dest" ] || fail "$dest is a symlink. Choose another BIN_DIR."
    tmp=$(mktemp -d "$bin/.phrust.XXXXXXXX") || fail "Cannot write to $bin."
    trap 'rm -r -- "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    printf 'Downloading Phrust %s for Linux x86-64…\n' "$version"
    curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 --connect-timeout 15 \
        --max-time 180 "$url" -o "$tmp/release.tar.gz" || fail 'Download failed.'
    (cd "$tmp" && printf '%s  release.tar.gz\n' "$digest" | sha256sum -c - >/dev/null) ||
        fail 'The archive did not match the published SHA-256 digest.'
    tar -xzf "$tmp/release.tar.gz" -C "$tmp" phrust
    chmod 755 "$tmp/phrust"
    [ "$("$tmp/phrust" --version)" = "phrust $version" ] || fail 'Could not run the downloaded binary. Check that libgcc_s.so.1 is installed.'
    if [ -f "$dest" ] && cmp -s "$tmp/phrust" "$dest"; then
        printf 'Phrust %s is already installed in %s.\n' "$version" "$bin"
    elif [ "${PHRUST_REPLACE:-0}" = 1 ] && [ -f "$dest" ]; then
        mv -T -- "$tmp/phrust" "$dest"
    else
        ln -T -- "$tmp/phrust" "$dest" || fail 'Existing file left intact. Set PHRUST_REPLACE=1 to update a regular file.'
    fi
    printf 'Ready: %s (%s)\n' "$dest" "$version"
    case ":${PATH:-}:" in
        *":$bin:"*) ;;
        *) printf 'Add %s to PATH before running phrust.\n' "$bin" ;;
    esac
    printf 'Quick start: https://phrust.dev/docs\n'
}

# Parse the complete function before doing anything when piped into sh.
install_phrust
