# phrust

A Rust HTTP/1 server that embeds PHP: one binary where you would otherwise run
nginx, a php-fpm pool, and FastCGI between them.

Three ways to run an application, because they suit different ones:

| mode | isolation by | needs from the application |
|---|---|---|
| `request-cycle` (default) | PHP's request shutdown, as php-fpm does | nothing |
| `worker` | the application, between requests | a worker script |
| `fork-per-request` | a fresh process forked from a warm zygote | an entry script that runs once |

phrust is an alternative to FrankenPHP, and it is honest about where the wins
are. On Magento it **ties nginx + php-fpm** on throughput and is ~1.87× ahead of
FrankenPHP's classic mode; in worker mode on Symfony it is ~1.37× *behind*
FrankenPHP. PHP itself is the bottleneck in every configuration, so the case for
phrust is one binary, process isolation with a per-request blast radius, and
**application compatibility** — not requests per second. Every number here is
measured, with the losses included: see [benchmarks](docs/benchmarks.md).

See [the design](docs/superpowers/specs/2026-08-21-phrust-v2.md).

## Tested against

Symfony, Laravel, WordPress and Magento, each in CI against a real
installation — including what does *not* work: WordPress is refused in worker
mode, with the measurement, and Magento needs a recipe phrust does not ship.
See [testing real applications](docs/testing-real-applications.md).

## Status

Early. The walking skeleton runs; see [docs/demo.md](docs/demo.md).

## Quick start

```bash
docker compose build dev
docker compose run --rm dev cargo test --workspace -- --test-threads=1
```

## Documentation

- [Development](docs/development.md) — how to build and test
- [Demo](docs/demo.md) — see a warm bootstrap with your own eyes
- [Benchmarks](docs/benchmarks.md) — measured, caveats included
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
