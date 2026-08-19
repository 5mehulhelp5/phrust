# SAPI lifecycle

## What a SAPI is

PHP separates the language engine from the thing that feeds it requests. That
thing is a **SAPI** — a Server API. `cli`, `fpm`, `cgi` and `apache2handler` are
all SAPIs. A SAPI is a `sapi_module_struct`: a name and a table of function
pointers the engine calls when it wants to write output, send headers, read the
request body, or populate `$_SERVER`.

phrust registers its own SAPI called `phrust`.

## Why not `php_embed`?

PHP ships an embed SAPI, and Fedora's `php-embedded` package provides the shared
library we link against. But `php_embed` is not the right *SAPI* for us:

- Its `ub_write` goes to stdout. We need output routed into a response frame.
- It owns module startup, including ini handling, on its own terms.
- Its request lifecycle assumes one script per process.

We link `libphp.so` (which `php-embedded` provides) but supply our own
`sapi_module_struct`. This is the same thing FrankenPHP does.

## Why the shim is C, not bindgen

Every version-sensitive call lives in `crates/phrust-sys/src/shim.c`:

- `php_module_startup()` and friends have changed signature between PHP
  versions. Calling them from C means the compiler checks them against the
  headers actually installed, so a version mismatch is a build error rather
  than memory corruption.
- `sapi_module_struct` is initialised through the `STANDARD_SAPI_MODULE_PROPERTIES`
  macro, which bindgen cannot express.
- It keeps the `unsafe` Rust surface to about ten declared functions instead of
  thousands of generated items.

## The callbacks we implement

| Callback | Purpose |
|---|---|
| `startup` | Calls `php_module_startup()`. Runs once per process, in the zygote. |
| `ub_write` | Every byte a script outputs. Forwarded to Rust, buffered per request. |
| `flush` | No-op: the master owns response streaming. |
| `send_headers` | Response status and headers. |
| `read_cookies` | Returns the `Cookie` header. |
| `register_server_variables` | Populates `$_SERVER`. |
| `log_message` | Engine-level log messages, routed to stderr. |
| `sapi_error` | PHP's own `php_error`. |

## The ini defaults, and why

```
display_errors=1     errors travel to the log rather than being swallowed
html_errors=0        this is a wire protocol, not a browser
output_buffering=0   ub_write must stream, not accumulate inside PHP
implicit_flush=1     same reason
max_execution_time=0 the master owns timeouts; PHP's would fight it
register_argc_argv=0 there is no command line here
```

## Engine startup is process-global

`php_module_startup()` may be called exactly once per process. This is why:

- the zygote is the only process that starts the engine, and children inherit it
  through `fork()`;
- `Interpreter::boot()` is guarded by a `OnceLock` and is idempotent;
- the test suite must run with `--test-threads=1`.

## The request lifecycle

```
php_request_startup()       begins a request; superglobals are built here
  php_execute_script(...)   compiles and runs a file
php_request_shutdown(NULL)  ends it; frees the request memory arena
```

phrust splits these into three separate calls rather than one `run_script`
helper, because the zygote needs to start a request, execute the boot script,
and then deliberately **not** shut it down. See [the fork model](fork-model.md).

## `zend_first_try` is mandatory

A PHP fatal error, or a call to `exit()`, unwinds the engine with `longjmp`.
If that unwinds through Rust stack frames, the result is undefined behaviour:
destructors do not run and the stack is left inconsistent.

Every call into the engine from Rust is therefore wrapped, inside the C shim,
in `zend_first_try { ... } zend_catch { ... } zend_end_try()`. The bailout is
converted into an ordinary error return value before it can reach Rust.

**This rule has no exceptions.** Any new entry point added to `shim.c` that can
execute PHP code must be wrapped the same way.
