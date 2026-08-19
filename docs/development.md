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
