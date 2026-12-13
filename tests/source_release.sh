#!/usr/bin/env bash
# Package the checked-out revision or an explicitly requested local snapshot.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
mkdir -p target/releases
case "${1:-}" in
  "")
    name=phrust-$(git rev-parse --short=12 HEAD)
    git archive --prefix=phrust/ HEAD | gzip -n > "target/releases/$name.tar.gz"
    ;;
  --snapshot)
    # Include new project files without altering the developer's index.
    name=phrust-worktree
    {
      git ls-files -z
      git ls-files -oz --exclude-standard -- crates tests php docs bench docker .github \
        | grep -zE '\.(rs|c|h|md|sh|py|php|toml|yml)$|^php/composer.json$|^docker/Dockerfile.zts$' || test "$?" = 1
    } | LC_ALL=C sort -zu | tar --no-recursion --null --files-from=- --mtime=@0 \
        --owner=0 --group=0 --numeric-owner --transform='flags=r;s,^,phrust/,' -cf - \
        | gzip -n > "target/releases/$name.tar.gz"
    ;;
  *) echo "Usage: bash tests/source_release.sh [--snapshot]" >&2; exit 2 ;;
esac
cd target/releases
sha256sum "$name.tar.gz" > "$name.sha256"
sha256sum -c "$name.sha256"
