# RC2 worker comparison

![Phrust RC2 native vs CGI, RC1 and FrankenPHP on Symfony and Laravel](assets/rc2-workers.png)

On Symfony, native input raised median throughput by **5.4%** over RC2
CGI and reduced CPU per request by **3.5%**. RC2 CGI itself measured
2.3% below the RC1 baseline. Relative to RC1 the native gain was 3.0%.

On Laravel, the measured **1.0%** gain over RC2 CGI sits inside the
round-to-round variation. Native used 1.9% less CPU per request, but p95
latency rose 5.7%. A higher p95 means a longer wait at the slow end.
The native runs ranged from 23,295 to 25,454 req/s. For this application
there is little evidence to switch purely for speed.

Both worker recipes retain the framework's own request factory and lifecycle.
Native input skips the automatic environment import and builds selected CGI
fields on demand. The earlier [Kinetis experiment](native-request.md#kinetis)
used a simplified adapter and different routes. Its gains describe a
different workload.

## Measurement details

| Worker | Symfony req/s | CPU µs/req | p95 ms | Laravel req/s | CPU µs/req | p95 ms |
|---|---:|---:|---:|---:|---:|---:|
| RC2 native | 56,058 | 88.43 | 1.243 | 25,047 | 176.24 | 2.998 |
| RC2 CGI | 53,166 | 91.66 | 1.440 | 24,811 | 179.60 | 2.836 |
| RC1 CGI | 54,439 | 90.82 | 1.280 | 24,978 | 178.38 | 2.821 |
| FrankenPHP worker | 52,375 | 96.65 | 1.543 | 24,166 | 191.53 | 3.008 |

- Local Linux loopback on an Intel Core Ultra 7 265K. Servers used CPUs 0–7.
  The oha 1.14.0 client used CPUs 8–19, HTTP/1.1 and 64 keep-alive connections.
  Four PHP workers per server, four Tokio threads per Phrust server.
- Four interleaved four-second rounds, two seconds of warmup per mode
  and a two-second cooldown before each interval. Medians use all four
  measured runs. No increase in the CPU package throttle counter.
- Both Phrust formats used the same RC2 executable with PHP 8.5.13 ZTS.
  The RC1 baseline uses the same PHP version and the local idle timer fix
  at `e3f15e5`. FrankenPHP 1.12.7 bundled PHP 8.5.9 ZTS. OPcache was on
  and JIT was off. The different PHP builds and extensions limit comparisons.
- Symfony 7.4.16 served anonymous `/whoami`. Laravel 13.26.1 served `/up`.
  Each server used the same worker script for the given framework. The
  Laravel series was repeated for all modes after fixing the worker session
  reset. Only that repeat is included. These endpoints exclude database
  work and do not measure logged-in traffic.
- CPU is the change in Linux process user plus system ticks across all
  server threads, divided by 100 ticks/s and completed requests. The client
  is excluded. p95 measures the latency at or below which 95% of requests
  completed, as observed by oha.

The [32 measured samples](../bench/results/2026-12-16-rc2-workers.csv)
cover 5,036,365 HTTP 200 responses with zero reported transport errors.
The harness checks expected application content before and after each
interval and aggregate response size during load.

## Reproduce

Follow the [native request build instructions](native-request.md#reproduce)
and put the baseline executable at `target/baseline`. Use a disposable
checkout with the [Composer fixtures](testing-real-applications.md).
The setup script installs current dependencies within the framework version
constraints. Record the lockfile hashes when comparing runs.

```bash
bash tests/setup-apps.sh
APP_ENV=prod APP_DEBUG=0 php apps/symfony/bin/console cache:clear
APP_ENV=production APP_DEBUG=false php apps/laravel/artisan config:cache
APP_ENV=production APP_DEBUG=false php apps/laravel/artisan view:cache
export RUST_LOG=warn TOKIO_WORKER_THREADS=4 CLIENT=8-19
export FRANKENPHP=bench/bin/frankenphp OHA=bench/bin/oha
BASELINE=target/baseline FRAMEWORKS=1 COOLDOWN=2 ROUNDS=4 SECONDS_PER_RUN=4 \
  OUTPUT=target/rc2-workers taskset -c 0-7 python3 -B bench/native_request.py target/zts/release/phrust
```

Change both CPU ranges for the host. A fresh output directory holds
binary hashes, the run configuration, individual oha JSON reports and
per-round metrics. Omit `FRANKENPHP` to skip the external reference.
