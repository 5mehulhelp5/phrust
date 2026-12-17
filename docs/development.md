# Development

## Everything runs in the container

phrust links against `libphp.so` and compiles a C shim against PHP's headers.
A normal workstation has neither: Fedora ships the headers only in `php-devel`
and the shared library only in `php-embedded`, and neither is installed by
default. Rather than ask every contributor to install build dependencies as
root, all builds and tests run inside the dev image.

```bash
docker compose build dev
docker compose run --rm dev cargo test --workspace -- --test-threads=1
```

A shell, when you want one:

```bash
docker compose run --rm dev bash
```

## Build with thread-safe PHP

The standard dev image supplies non-thread-safe PHP (NTS). For
[in-process workers](worker-mode.md#in-process-workers), build the extra
image with PHP's Zend Thread Safety (ZTS) enabled.

```bash
docker build -t phrust-dev -f docker/Dockerfile docker
docker build -t phrust-dev-zts -f docker/Dockerfile.zts docker
docker run --rm -u "$(id -u):$(id -g)" -v "$PWD:/work" phrust-dev-zts \
  bash -ec 'cargo build --locked --release -p phrust && python3 tests/in_process.py'
```

The PHP configuration tests use live HTTP requests to verify file selection,
INI precedence, literal values and overrides. Run the first command in the
standard image and the second in the ZTS image after building each release.

```bash
python3 tests/php_ini.py target/release/phrust
python3 tests/php_ini.py target/zts/release/phrust --in-process
```

Run `python3 tests/store.py` in the ZTS container to test session cleanup,
the cache, concurrent requests and LMDB process workers. With the disposable
Composer fixtures installed, `python3 tests/store_adapters.py` also exercises
the Symfony and Laravel adapters. See the [verification commands](shared-store.md#verify-the-installation)
for the optional FrankenPHP comparison. The Rust table tests run independently
of PHP with `cargo test --locked -p phrust-store`.

The binary is `target/zts/release/phrust`. Run it in the ZTS image so
the dynamic loader finds the matching library. The image installs the
embedded PHP build in `/opt/php-zts`. The distribution's PHP CLI remains
available to Composer. Keep the two sets of PHP extensions separate.

For a custom installation built with `--enable-zts --enable-embed=shared`,
set `PHRUST_PHP_CONFIG` to its `bin/php-config`, point `LD_LIBRARY_PATH`
at its `lib` directory and build with `CARGO_TARGET_DIR=target/zts`.
The headers and runtime library must come from the same installation.
The shim initializes PHP's thread resource manager before SAPI startup,
following [PHP's embedding implementation](https://github.com/php/php-src/blob/php-8.5.13/sapi/embed/php_embed.c).

## Why the workspace tests use `--test-threads=1`

PHP module startup runs once per process. The default build also shares
request globals across the entire process. The interpreter tests rely on
the owner thread to start and end requests. The ZTS tests exercise the
separate worker attachment API using a running server.

## Why the `target` directory is a volume

The host and the container have different toolchains and different linked
libraries. Sharing a `target/` between them produces confusing link errors, so
`docker-compose.yml` mounts a named volume over it.

## The docs as HTML

The Markdown under `docs/` is also an [mdBook](https://rust-lang.github.io/mdBook/):
`docs/SUMMARY.md` is the table of contents and `book.toml` at the repository
root is the configuration. Building needs no PHP and therefore no container:

```bash
cargo install mdbook --locked   # once
mdbook build                    # renders into target/book/
mdbook serve --open             # or: rebuild on change and open a browser
```

The output lands in `target/book/`, which is already ignored. A page added
under `docs/` is not in the book until `SUMMARY.md` lists it — the build warns
about chapters it cannot find, so a renamed file fails loudly rather than
silently dropping out of the rendered docs.

## Layout

| Path | Purpose |
|---|---|
| `crates/phrust-sys` | C shim over libphp, raw FFI |
| `crates/phrust-php` | Safe interpreter and request handles |
| `crates/phrust-proto` | Master/child wire protocol |
| `crates/phrust-zygote` | Boot once, fork warm children |
| `crates/phrust-master` | HTTP/1 termination and dispatch |
| `crates/phrust` | Binary and CLI |
| `fixtures/` | PHP fixture applications used by tests |
| `docs/` | User and internals documentation |

## The `unsafe` boundary

`unsafe` is permitted in exactly three crates, and the compiler enforces the rest
with `#![forbid(unsafe_code)]`. Audited on 2026-08-19:

| Crate | `unsafe` occurrences | Why |
|---|---|---|
| `phrust-sys` | 13 | FFI declarations, the two callbacks PHP invokes, and the calls into the shim |
| `phrust-zygote` | 3 | `fork()`, `_exit()`, `wait()` |
| `phrust-php` | 0 | Safe wrappers only — it needs none |
| `phrust-proto` | 0 | `forbid(unsafe_code)` |
| `phrust-master` | 0 | `forbid(unsafe_code)` |
| `phrust` | 0 | — |

If this table grows, that is a design change and should be argued for, not
absorbed. Re-check with:

```bash
for c in crates/*/; do
  echo "$(basename $c): $(grep -rn unsafe $c/src/ | grep -v 'forbid(unsafe_code)' | wc -l)"
done
```


## Before making a performance claim

For the [current RC1 results](benchmarks.md), follow the
[in-process benchmark method](benchmark-method.md). It uses the same PHP
patch version on both servers and measures server memory and CPU as well
as throughput.

To repeat the [earlier process-worker comparison](benchmark-history.md#phrust-against-frankenphp),
run the following commands in the development container.

```bash
bench/fetch-tools.sh          # once: frankenphp and oha, ~190MB, not committed
cargo build --release
bench/four-way.sh /work/apps/symfony /whoami
bench/four-way.sh /work/apps/laravel /up
```

The four-way script measures Phrust process workers, Phrust request-cycle,
FrankenPHP worker and FrankenPHP classic on the same application. Both
worker configurations use the same script. Keep the results of this
experiment separate from the in-process comparison.

### Checks for the four-way comparison

- **Both worker modes must actually be workers.** Distinct boot ids across twelve
  requests must not exceed the worker count. If a server is rebuilding the
  application per request, its throughput figure means nothing.
- **Every server is warmed until it stops getting faster**, rather than for a
  fixed number of requests. A fixed warmup was a guess, and it was wrong: Laravel
  under phrust was still climbing after 300 requests each — 3.7k, then 10.6k,
  then 14.1k — which would have been published as a loss it had not taken.
- **Servers are measured interleaved, with the order rotated.** Core clocks on a
  loaded machine swing by more than the difference being measured, so a fixed
  order hands the win to whoever runs while the CPU is cool. This turned a 1.8x
  difference into a reported 1.0x once already.
- **The load generator is `oha`, not `ab`.** `ab` is single-threaded and capped
  both servers at ~50k req/s regardless of workers or concurrency, which turned a
  real 66-85% gap into a published 5%. If a benchmark's numbers stop responding
  to the variable you are changing, you are measuring the instrument.

## Worker input checks

The [experimental AMPHP driver](amphp.md) has its own compile-time
feature and tests for overlapping requests. The checks below cover
regular workers.

After installing the disposable applications with `bash tests/setup-apps.sh`,
run these checks in the ZTS development image.

```bash
for test in native_request request_format psr7 native_frameworks; do
  python3 -B "tests/$test.py" target/zts/release/phrust
done
```

For NTS use `target/release/phrust --process-only`. The configuration and
native lifetime checks need only the binary. The PSR-7 tests need
`composer install --working-dir=php/psr7 --no-dev`. The framework check
requires the matching worker scripts and fixture routes in both applications.
It interleaves two users and an anonymous visitor on one reused worker.

## GitHub Actions and release checks

The [CI workflow](https://github.com/jakwinkler/phrust/actions/workflows/ci.yml)
runs for pull requests, merge queues, pushes to `main` and `release/**`,
version tags, manual dispatches and a weekly schedule on Monday at 03:17 UTC.
It has read-only repository access. It never tags, publishes or deploys.

- **Test suite** builds the source archive, runs formatting, Clippy with default
  and all features, Rust tests, PHP lifecycle and framework checks, then tests
  PHP ZTS and both store modes. Missing Laravel or Symfony fixtures fail this job.
  The two Magento tests need an isolated installation, MariaDB and OpenSearch.
  Run those separately using [the application guide](testing-real-applications.md).
- **Docs build** renders the book with mdBook 0.5.4.
- **Linux package and rollback** builds the Linux x86-64 archive and checks
  the executable, version, checksum and license files. It exercises a temporary
  installer on loopback HTTPS as root and UID 10001 in separate Debian containers.
  It also checks a bad digest, an existing file, repeat installation, PHP startup,
  HEAD followed by GET, and shutdown. It verifies LMDB continuity through
  1.0.0 → candidate → 1.0.0 and RC1 → candidate → RC1 on separate disposable
  databases. It runs HTTP and Chromium
  tests against the extracted binary and keeps the archive and checksum for 14 days.

A version tag must match the Cargo workspace version, with an optional leading
`v`. The weekly run, version tags and manual runs with **extended** enabled
exercise two five-minute workloads, recycling every 5,000 requests per worker
and then running with recycling disabled. Each workload checks eight independent
sessions, cache counters, evictions, memory, descriptors, readiness and shutdown.
JSON Lines samples are retained for 14 days. The routine ZTS job keeps its two
20-second checks.

To repeat the packaging checks on a clean Linux x86-64 checkout with Docker,
the pinned Rust toolchain, Node.js, Python 3.11+ and Chromium dependencies, run

```bash
bash website/deploy/build-release.sh
bash tests/ci/verify-package.sh
npm install --prefix target/browser --no-save --ignore-scripts playwright@1.65.1
target/browser/node_modules/.bin/playwright install chromium
NODE_PATH="$PWD/target/browser/node_modules" bash tests/ci/browser.sh target/verified/candidate/phrust
```

The build downloads PHP and build dependencies. Rollback uses the pinned
1.0.0 and RC1 archives with independent SHA-256 checks. The installer
checks run in containers with external networking disabled. The live installer
stays untouched. After publishing, `bash website/tests/install.sh` without
arguments separately tests the public download. The weekly and extended
jobs also check the public installer URL, version, digest and actual download
against the latest stable GitHub release. Run this check locally with
`python3 -B website/tests/published.py`.

The same jobs run `tests/session_parity.py` against the candidate and a
checksum-pinned FrankenPHP 1.12.7 binary. The comparison covers functional
session behavior. The two binaries can bundle different PHP patch versions.

The ZTS job also builds the experimental AMPHP feature into a separate
target directory. It verifies the default build rejects that feature,
tests configuration and shutdown, and runs the documented quote handler.
The downloadable package keeps AMPHP disabled.
