#!/bin/bash
# Called in the Debian builder by build-release.sh.
set -euo pipefail
export PATH="/opt/rust/bin:$PATH"
mkdir -p "$HOME"
cd /work
cargo rustc --offline --locked --release -j4 -p phrust --bin phrust -- \
 -C link-arg=-Wl,--start-group \
 -C link-arg=/opt/static/lib/libxml2.a -C link-arg=/opt/static/lib/libonig.a \
 -C link-arg=/usr/lib/x86_64-linux-gnu/libssl.a \
 -C link-arg=/usr/lib/x86_64-linux-gnu/libcrypto.a \
 -C link-arg=/usr/lib/x86_64-linux-gnu/libsqlite3.a \
 -C link-arg=/usr/lib/x86_64-linux-gnu/libz.a \
 -C link-arg=-Wl,--end-group -C link-arg=-Wl,--export-dynamic -C strip=symbols
cp /dist/target/release/phrust /dist/phrust
ldd /dist/phrust
/dist/phrust --version
# Preserve the notices for PHP, its bundled libraries and static dependencies.
(
  cd /tmp/php-8.5.13
  for f in LICENSE Zend/LICENSE TSRM/LICENSE ext/bcmath/libbcmath/LICENSE \
      ext/mbstring/libmbfl/LICENSE ext/lexbor/{LICENSE,NOTICE} ext/date/lib/LICENSE.rst \
      ext/fileinfo/libmagic/LICENSE ext/uri/uriparser/COPYING* ext/standard/libavifinfo/LICENSE \
      /opt/static-src/libonig-*/COPYING /opt/static-src/libxml2-*/{Copyright,COPYING} \
      /usr/share/doc/{libssl-dev,libsqlite3-dev,zlib1g-dev}/copyright \
      /usr/share/common-licenses/Apache-2.0; do
    printf '\n\n--- %s ---\n\n' "$f"
    cat "$f"
  done
) > /dist/runtime-licenses.txt
