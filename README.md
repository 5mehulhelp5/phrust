# Phrust

Phrust embeds PHP in a Rust HTTP/1.1 server. Run an existing PHP application
with a fresh request cycle or boot it once per worker. [Phrust 1.0.0](https://github.com/jakwinkler/phrust/releases/tag/v1.0.0)
includes [configurable worker input](docs/native-request.md) and supports an
optional [PSR-7 adapter](php/psr7/README.md).

## Install

The Linux x86-64 binary includes PHP 8.5.13 ZTS and needs glibc 2.35+ and libgcc.

```sh
curl -fsSL https://phrust.dev/install.sh | sh
```

The installer checks the archive's SHA-256 digest and installs to
`$HOME/.local/bin` or `/usr/local/bin` for root. See the [installation guide](https://phrust.dev/docs)
for PATH, upgrades and Docker, or [inspect the installer](website/public/install.sh).

From your PHP project, generate a configuration once and start the server.

```sh
phrust init .
phrust serve --config phrust.toml
```

[Configuration reference](https://phrust.dev/docs/configuration) ·
[Worker benchmarks](https://phrust.dev/benchmarks) · [AI agent guides](https://phrust.dev/llms.txt)

## Execution modes

| mode | isolation by | needs from the application |
|---|---|---|
| `request-cycle` (default) | PHP's request shutdown, as php-fpm does | nothing |
| `worker` | the application, between requests | a worker script |
| `fork-per-request` | a fresh process forked from a warm zygote | an entry script that runs once |

Worker mode also supports [in-process PHP threads](docs/worker-mode.md#in-process-workers).
Build with ZTS PHP and add `--in-process` to run the HTTP server and PHP
workers in one process. The default keeps separate worker processes.

**[AMPHP (Experimental)](docs/amphp.md)** is an opt-in driver for
stateless, asynchronous handlers. Try the two-request PHP example, learn
what to reset between requests and see the [RC2 measurements](docs/rc2-multi.md).
The local ZTS build needs `--features amphp`. Sessions are disabled in this driver.

In [the RC1 comparison](docs/benchmarks.md), Phrust's in-process workers
served 4.1% more requests per second on Symfony `/whoami` and 3.1% more on
Laravel `/up` than FrankenPHP workers. The PHP extension sets differed.
These results apply to the two tested routes and the shared-process model.
For independent crash recovery, benchmark the default process workers on
your own application.

See [the design](docs/superpowers/specs/2026-08-21-phrust-v2.md).

## Tested against

CI installs Symfony 7.4 and Laravel 13 and runs their adapter tests.
Magento requires a separate installation and an explicit test run. WordPress
compatibility has been checked manually. Neither has a supported worker recipe.
See [testing real applications](docs/testing-real-applications.md).

## Development

```bash
docker compose build dev
docker compose run --rm dev cargo test --workspace -- --test-threads=1
```

## Documentation

- [Development](docs/development.md) — how to build and test
- [Demo](docs/demo.md) — see a warm bootstrap with your own eyes
- [Benchmarks](docs/benchmarks.md) — throughput, memory, CPU and worker isolation
- [Benchmark history](docs/benchmark-history.md) — earlier experiments and corrections
- [Shared cache and sessions](docs/shared-store.md) — memory, LMDB and framework adapters
- [Testing real applications](docs/testing-real-applications.md) — Symfony, session isolation, security
- [Deployment](docs/deployment.md) — what to put in front, how to stop it, what to watch
- [Getting started](docs/getting-started.md) — `phrust init`, and running any PHP app
- [Running Symfony](docs/running-symfony.md) — quick start, worker mode, troubleshooting
- [Running Laravel](docs/running-laravel.md) — quick start, worker mode, troubleshooting
- [Worker mode](docs/worker-mode.md) — the application boots once and serves
- [Warm boot](docs/warm-boot.md) — what it is worth, measured
- [Configuration](docs/configuration.md) — `phrust.toml`, routing, pool
- [Serving applications](docs/serving-applications.md) — document root, routing, security rules
- [Troubleshooting](docs/troubleshooting.md)
- [Design spec v2](docs/superpowers/specs/2026-08-21-phrust-v2.md) — current
- [Design spec v1](docs/superpowers/specs/2026-08-19-phrust-design.md) — superseded
- [Implementation plan](docs/superpowers/plans/2026-08-19-phrust-v1.md)
- Internals: [warm request mechanism](docs/internals/warm-request-mechanism.md) ·
  [fork model](docs/internals/fork-model.md) ·
  [superglobals](docs/internals/superglobals.md) ·
  [failure model](docs/internals/failure-model.md) ·
  [differential testing](docs/internals/differential-testing.md) ·
  [memory](docs/internals/memory.md) ·
  [SAPI lifecycle](docs/internals/sapi-lifecycle.md) ·
  [protocol](docs/internals/protocol.md)

## Licence

[MIT](LICENSE)
