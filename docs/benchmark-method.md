# Reproduce the worker comparison

## Compare the 1.0.0 and 1.0.1 packages

Use a disposable Linux x86-64 checkout with Python 3.11+, PHP 8.5 CLI,
Composer, `taskset` and oha 1.14.0. Unpack each verified release archive
in its own directory. The test copies the fixtures, prepares production
caches and checks the response body and worker counters around each sample.
The framework versions can change when Composer resolves dependencies.
Compare the lockfile and worker hashes in `report.json` before pooling results.

```bash
bash tests/setup-apps.sh
python3 -B bench/release_compare.py \
  --baseline target/1.0.0/phrust --candidate target/1.0.1/phrust \
  --fixtures apps --php php --oha bench/bin/oha \
  --frankenphp bench/bin/frankenphp \
  --server-cpus 0-7 --client-cpus 8-19 --out target/comparison
```

Choose disjoint CPU sets available on your machine and a fresh output directory.
Use `--check` for a short validation run. For the longer comparison, omit
`--frankenphp bench/bin/frankenphp` and add `--seconds 60`. Run twice,
swapping the paths passed to `--baseline` and `--candidate` on the second
run to reverse the startup order. Use the actual version in each report
to group the measurements. The published 60-second CSV uses version
numbers. In the 10-second CSV, baseline is 1.0.0 and candidate is 1.0.1.
The output includes the raw oha samples, `report.json` and `runs.csv`.
The three-server run uses the original FrankenPHP
and oha binaries identified [below](#prepare-a-repeat-run).

Each server keeps four workers warm. The load generator sends HTTP/1.1
requests over 64 persistent connections to one server at a time. After
warmup, each route runs for six rounds with the server order rotated
through all permutations. Each sample lasts 10 seconds by default.
Take each metric's median independently.
The harness divides server process CPU time from Linux `/proc` by completed
requests. It samples proportional set size (PSS) after each run while the
other servers remain resident. Shared pages count proportionally. Hardware
cycle counters were unavailable for this comparison.

## RC1 comparison

The [RC1 results](benchmarks.md) cover one Phrust process with four
PHP threads and one FrankenPHP process with four workers. The older
[process-worker experiment](benchmark-history.md#phrust-against-frankenphp)
used a different request path. Running `bench/four-way.sh` repeats that
experiment.

## Verify the published values

From the repository root, recompute the medians with Python 3. The input
is the same file served at [phrust.dev/benchmarks.json](https://phrust.dev/benchmarks.json).
Each row in the [CSV](https://phrust.dev/benchmarks.csv) is one timed run.

```bash
python3 - <<'PY'
import json
from pathlib import Path
from statistics import median

report = json.loads(Path("website/data/benchmarks.json").read_text())
total = 0
for route in report["routes"].values():
    for server, series in route["servers"].items():
        runs = series["runs"]
        assert [r["round"] for r in runs] == [1, 2, 3, 4, 5]
        for r in runs:
            assert abs(r["cycles"] / r["requests"] - r["cycles_per_request"]) < 1e-6
            total += r["requests"]
        values = {k: round(median(r[k] for r in runs), 3) for k in series["median"]}
        assert values == series["median"]
        print(route["path"], server, values)
assert total == 6_180_750
PY
```

Compute each metric independently. For example, take the median of the five
cycles-per-request ratios. For p95, take the median of the five latency
percentiles. Compute relative changes before rounding for display.

| Throughput across five runs | Phrust req/s | FrankenPHP req/s |
|---|---:|---:|
| Symfony 7.4 `/whoami` | 37,196–37,775 | 35,835–36,283 |
| Laravel 13 `/up` | 24,336–25,513 | 24,380–24,812 |

## Prepare a repeat run

Use a disposable Linux x86-64 checkout. The measured server source is in
[5455bb0](https://github.com/jakwinkler/phrust/tree/5455bb0fb9409c1480e85f0a5169094392d00e38).
The measurements predate the RC1 fix for output after HEAD requests. All
timed requests used GET. The published runs used PHP **8.5.9 ZTS** on
both servers. The standalone Phrust installer bundles PHP 8.5.13 ZTS.

Place Linux x86-64 builds of [FrankenPHP 1.12.7](https://github.com/php/frankenphp/releases/tag/v1.12.7)
and [oha 1.14.0](https://github.com/hatoo/oha/releases/tag/v1.14.0) in
`bench/bin/` and make them executable. Check each download against its
publisher's digest. `bench/fetch-tools.sh` follows the latest releases.

**Check the PHP version even if the FrankenPHP version matches.** The
original FrankenPHP 1.12.7 binary bundled PHP 8.5.9 and Caddy 2.11.4.
The `frankenphp-linux-x86_64` asset downloaded from the same release on
2026-12-13 bundled PHP 8.5.11 and Caddy 2.11.7. The published oha binary
also differs from the local Cargo build. A run with these downloads is a
new comparison. Here are the SHA-256 hashes of the original test binaries.

```text
e73dafcf99d03374848b2d41dce12418f963f088a56995c69d8f2aeb9869ad40  bench/bin/frankenphp
3577f8e145a1960d5f4975a6640f8f8cdbdd976c3e30283581372e3f2e56a831  bench/bin/oha
```

Build the [ZTS image](development.md#build-with-thread-safe-php) with
the PHP version reported by FrankenPHP. The source hashes below correspond
to PHP [8.5.9](https://www.php.net/releases/index.php?json&version=8.5.9)
and [8.5.11](https://www.php.net/releases/index.php?json&version=8.5.11).
Use a Linux Docker host with access to hardware performance counters and
the `perf` tool for the CPU measurements.

```bash
set -e
sha256sum bench/bin/{frankenphp,oha}
version=$(bench/bin/frankenphp version)
echo "$version"
php_version=$(awk '$3 == "PHP" {print $4}' <<< "$version")
case "$php_version" in
  8.5.9)  sha=0db7855f25bcd0ab1d592cdb35e284d6f6a5d2ae0f6f621122e364cc39b708f4 ;;
  8.5.11) sha=d9be75c08e8c316f4c8f4194d8fbe1750a15f6a6d9d4e3fe72082abeeb800360 ;;
  *) echo "Check the PHP version and source digest before building" >&2; exit 1 ;;
esac
docker build -t phrust-dev -f docker/Dockerfile docker
docker build -t phrust-rc1-bench -f docker/Dockerfile.zts \
  --build-arg PHP_VERSION="$php_version" --build-arg PHP_SHA256="$sha" docker
docker run --rm --init -it --name phrust-bench -u "$(id -u):$(id -g)" \
  -v "$PWD:/work" phrust-rc1-bench bash
```

In the container, build the release, install the fixtures and cache their
production configuration. Record the generated Composer lockfiles for
future runs. The fixture installer selects compatible patch versions, so
dependency versions can change.

```bash
set -e
export HOME=/tmp/user COMPOSER_HOME=/tmp/composer APP_DEBUG=0
mkdir -p "$HOME" target/worker-test/ini
bench/bin/frankenphp version
/opt/php-zts/bin/php -v         # check the PHP version and ZTS
bench/bin/oha --version        # 1.14.0
cargo build --locked --release -p phrust
bash tests/setup-apps.sh
cp docs/fixtures/laravel/public/phrust-worker.php apps/laravel/public/
APP_ENV=prod php apps/symfony/bin/console cache:clear
APP_ENV=production php apps/laravel/artisan config:cache
APP_ENV=production php apps/laravel/artisan view:cache
```

## Start both servers

Run the following block once per framework in the container. Start with
Symfony. After measuring it, stop both servers and repeat with `app=laravel`.
The original host was an Intel Core Ultra 7 265K. Use disjoint CPU sets
appropriate to your host. Keep both servers resident and load one at a time.

```bash
app=symfony
case "$app" in
  symfony) export APP_ENV=prod; route=/whoami ;;
  laravel) export APP_ENV=production; route=/up ;;
esac
export APP_DEBUG=0 RUST_LOG=warn
pub="$PWD/apps/$app/public"
out="$PWD/target/worker-test"
cat > "$out/ini/99-compare.ini" <<'INI'
opcache.enable=1
opcache.enable_cli=1
opcache.validate_timestamps=0
opcache.file_update_protection=0
opcache.memory_consumption=256
opcache.max_accelerated_files=60000
opcache.jit=disable
opcache.jit_buffer_size=0
realpath_cache_size=10M
realpath_cache_ttl=7200
memory_limit=512M
display_errors=0
log_errors=1
session.save_path=/tmp
INI
cat > "$out/$app.Caddyfile" <<EOF
{
    auto_https off
    admin off
    frankenphp {
        num_threads 5
        worker {
            file $pub/phrust-worker.php
            num 4
        }
    }
}
:18531 {
    bind 127.0.0.1
    root $pub
    @dynamic not file
    rewrite @dynamic /phrust-worker.php
    php
}
EOF
PHP_INI_SCAN_DIR=":$out/ini" taskset -c 0-7 target/zts/release/phrust serve \
  --listen 127.0.0.1:18530 --docroot "$pub" --mode worker --in-process \
  --worker "$pub/phrust-worker.php" --children 4 > "$out/$app-phrust.log" 2>&1 &
phrust_pid=$!
PHP_INI_SCAN_DIR="$out/ini" taskset -c 0-7 bench/bin/frankenphp run \
  --config "$out/$app.Caddyfile" > "$out/$app-franken.log" 2>&1 &
franken_pid=$!
```

Verify the effective PHP settings in the workers. Both used OPcache with
timestamp checks off and JIT disabled. Phrust loaded 36 PHP extensions,
with `auto_globals_jit=0` and `implicit_flush=1`. FrankenPHP loaded 78,
with `auto_globals_jit=1` and `implicit_flush=0`. These differences limit
what can be attributed to the HTTP server alone.

## Collect the samples

Check readiness and response content on both ports. Before and after load,
the original test sampled 32 responses per server. We compared bodies
after normalizing the Symfony PID or Laravel render time and checked
`X-Phrust-Boot` and `X-Phrust-Requests` for continued worker reuse.

```bash
for port in 18530 18531; do
  curl -fsSi --retry 5 --retry-connrefused --retry-delay 1 \
    -H 'Host: localhost' "http://127.0.0.1:$port$route"
done

sample() {
  taskset -c 8-19 bench/bin/oha --no-tui --output-format json \
    --http-version 1.1 --disable-compression -H 'Host: localhost' \
    -c 64 -z "$2" -w -t 10s -r 0 "http://127.0.0.1:$1$route" \
    > "$out/$app-$1-$3.json"
}
```

Warm each server with `sample 18530 3s warm1` or `sample 18531 3s warm1`.
Repeat with a new label until throughput changes by less than 5% between
consecutive samples, up to five attempts. Both servers settled after two
warmups on each route.

Run five 10-second rounds. Start round one with `sample 18530 10s round1`
then `sample 18531 10s round1`. Reverse that order for even rounds. For
each timed sample, collect the following server measurements. In a second
terminal on the host, use `docker top phrust-bench -eo pid,comm,args`
to identify the server process by command line. Set `pid` to its **host**
PID. The container's `$phrust_pid` and `$franken_pid` are local to its PID
namespace.

| Metric | Measurement |
|---|---|
| Cycles/req | Attach `perf stat -e cpu_core/cycles/ -p "$pid"` to the server before starting oha. Stop perf immediately afterward. Divide total hardware cycles across server threads by HTTP 200 responses. |
| CPU µs/req | Read fields 14 and 15 of `/proc/PID/stat` before and after the sample. Sum the user and system tick deltas, multiply by one million, then divide by `getconf CLK_TCK` and successful responses. |
| PSS MiB | Read `Pss:` in `/proc/PID/smaps_rollup` immediately after each run and divide KiB by 1,024. Shared pages count proportionally. Measuring peaks or long-term growth requires separate sampling. |

Phrust listens on port 18530 and FrankenPHP on 18531. CPU metrics
exclude oha. The hardware event above is specific to the tested Intel
performance cores. Use a supported cycle event for your CPU and check
counter coverage. The event ran for 100% of each recorded sample.

Reject runs with client errors, non-200 responses, unexpected response
sizes or worker restarts. The published runs had 6,180,750 successful
responses and zero client errors. Stop both servers with
`kill "$phrust_pid" "$franken_pid"` and `wait` before switching frameworks.
Keep the results of a new campaign separate from the published samples.
