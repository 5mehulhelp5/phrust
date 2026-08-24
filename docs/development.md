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

## Why `--test-threads=1` is mandatory

PHP's engine state is **process-global**. `php_module_startup()` may be called
exactly once per process, and the request state that `SG()` reaches into is a
single global structure. Cargo's default test harness runs tests on multiple
threads in one process, which would have several tests starting and ending PHP
requests on top of each other.

This is not a limitation we intend to remove. It reflects how PHP actually
works, and it is the same reason the zygote must be single-threaded.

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

Run the comparison, and run it against FrankenPHP:

```bash
bench/fetch-tools.sh          # once: frankenphp and oha, ~190MB, not committed
cargo build --release
bench/four-way.sh /work/apps/symfony /whoami
bench/four-way.sh /work/apps/laravel /up
```

It measures phrust worker, phrust request-cycle, FrankenPHP worker and
FrankenPHP classic together, on the same application and the same worker script,
warming each until its throughput settles. The current numbers and what they mean
are in [benchmarks](benchmarks.md).

The point of running it every time is to find out whether phrust is faster, not
to confirm that it is. On Symfony and Laravel it is currently 1.2-1.4x behind
FrankenPHP in worker mode, and the profile said why: the master burned two cores
relaying requests while the children sat idle a quarter of the time. `pool.direct`
is that change — it takes the master out of the request path and is worth about
1.8x — and FrankenPHP is still about 1.37x ahead of it.

That deficit is a roughly fixed per-request cost, so it decides a benchmark whose
response is a few bytes and disappears on one that is not: the same comparison
running a resident Magento application on both servers is a tie. Neither result
excuses the other, and both are in [benchmarks](benchmarks.md).

Two things the script checks that a throughput number alone would not:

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
