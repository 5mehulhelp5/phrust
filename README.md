# phrust

A Rust HTTP/1 server that embeds PHP and boots your application **once**.

A single-threaded zygote process starts the PHP engine, runs your bootstrap, and
then forks children that inherit the warm heap copy-on-write. Requests are served
by children that never re-run the bootstrap — the cost PHP normally pays on every
single request.

phrust is an alternative to FrankenPHP. It is honest about where the wins are:
PHP itself remains the bottleneck, and the point is **application compatibility**,
not microseconds. See [the design](docs/superpowers/specs/2026-08-19-phrust-design.md).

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
- [Getting started](docs/getting-started.md) — `phrust init`, and running any PHP app
- [Running Symfony](docs/running-symfony.md) — quick start, worker mode, troubleshooting
- [Running Laravel](docs/running-laravel.md) — quick start, worker mode, troubleshooting
- [Worker mode](docs/worker-mode.md) — the application boots once and serves
- [Warm boot](docs/warm-boot.md) — what it is worth, measured
- [Configuration](docs/configuration.md) — `phrust.toml`, routing, pool
- [Serving applications](docs/serving-applications.md) — document root, routing, security rules
- [Troubleshooting](docs/troubleshooting.md)
- [Design spec](docs/superpowers/specs/2026-08-19-phrust-design.md)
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

MIT
