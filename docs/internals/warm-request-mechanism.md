# The warm request mechanism

How phrust serves a request without re-running the application's bootstrap, and
what that costs. Everything here was established by experiment against PHP 8.5;
the tests that establish it are named at each step so the claims stay honest.

## The finding that shapes everything

**A PHP request cycle destroys the warm heap.**

`crates/phrust-sys/tests/request_cycle.rs` boots an application inside a
request, then calls `php_request_shutdown()` and `php_request_startup()`:

```
inside the boot request : BOOTED CLASS_PRESENT OBJECT_alive
after a request cycle   : SCALAR_GONE CLASS_GONE OBJECT_GONE
```

Globals, the class table and live objects all vanish. `php_request_shutdown()`
frees the request memory arena, which is where the booted application lives.

So a child can **never** run a request cycle mid-life. Whatever per-request
freshness we need has to be achieved without it.

## What can be cycled: SAPI state

`crates/phrust-sys/tests/sapi_cycle.rs` establishes the counterpart:

```
after sapi_deactivate + sapi_activate, round 1 : BOOTED CLASS_PRESENT OBJECT_alive
after sapi_deactivate + sapi_activate, round 2 : BOOTED CLASS_PRESENT OBJECT_alive
```

`sapi_activate()` resets the response header list, `headers_sent`, and the POST
plumbing, and it does **not** touch the executor heap. That is the seam phrust
serves requests through:

```
zygote:  php_module_startup()          once per process
         php_request_startup()         once, never shut down
         execute boot script           once  ← the application boots here
         fork()

child:   sapi_deactivate()             ┐
         set SG(request_info)          │ per request,
         sapi_activate()               │ warm heap untouched
         php_hash_environment()        ┘
         execute handler
         flush + collect response
```

## Three things that were not obvious

Each of these was a failing test before it was a line of code.

### 1. `auto_globals_jit` must be off

PHP builds `$_SERVER`, `$_GET` and friends lazily, and with
`auto_globals_jit=On` (the default) the callbacks fire at **compile** time. A
script compiled during request 1 and reused for request 2 therefore keeps
request 1's superglobals forever — the second request in
`tests/superglobals.rs` reported `method=GET` while serving a POST.

phrust sets `auto_globals_jit=0` so `zend_activate_auto_globals()` rebuilds them
eagerly on every request. This is a real cost — all superglobals are built
whether or not the script touches them — paid deliberately for correctness.

### 2. `SG(server_context)` must be non-NULL

`sapi_activate()` only creates the request-body stream when `SG(server_context)`
is set; it uses that pointer as "is there really a request here?". With it NULL,
`$_POST` was silently always empty. phrust points it at a stable sentinel, since
its request state lives on the Rust side.

### 3. Sessions leak between requests — and it is a security bug

This one matters most. ext/session writes the session back and clears its state
in **RSHUTDOWN**, which a reused child never runs. Observed before the fix:

```
request 1 (session aaaa…) → sid=aaaa…  seen=1  secret=secret-for-aaaaaa
request 2 (session bbbb…) → sid=aaaa…  seen=2  secret=secret-for-aaaaaa
                                ^^^^^ request 2 was served request 1's session
```

PHP reports *"Ignoring session_start() because a session is already active"*,
disregards the incoming cookie entirely, and hands over the previous request's
session. On a shop, customer 2 sees customer 1's cart.

Both runtimes handle session cleanup in native code. See
[FrankenPHP's worker lifecycle](https://github.com/php/frankenphp/blob/v1.12.7/frankenphp.c#L450-L519)
and [PHP's own session lifecycle](https://github.com/php/php-src/blob/php-8.5.9/ext/session/session.c#L111-L195).

Phrust flushes active sessions after output handlers run, before the worker
waits for more work. It also drops the session ID,
the lazy-write snapshot, the engine reference and the global `$_SESSION` array.
This includes the transition from bootstrap and requests that explicitly closed
or aborted a session. A handler registered at bootstrap remains installed.
If `session.auto_start` is enabled, the new cookies are in place before PHP
opens the next session. Applications must still reset any data they kept in
their own objects, static properties, references or globals.

`crates/phrust-sys/tests/sessions.rs` is the regression guard, and it checks
both halves: different sessions stay separate, **and** returning to an earlier
session resumes it, proving the data was really written back.

## Request ends: `Reuse` and `Final`

```rust
pub enum RequestEnd { Reuse, Final }
```

| | `Reuse` (child serves more) | `Final` (child's last request) |
|---|---|---|
| `$_SERVER`, `$_GET`, `$_POST`, `$_COOKIE`, `$_FILES` | correct | correct |
| Response headers and status | correct | correct |
| `$_SESSION` isolation and persistence | correct (shim closes the session) | correct |
| `register_shutdown_function()` | **does not run** | runs |
| Object destructors | **do not run** | run |
| Request memory reclaimed | no — bounded by `requests_per_child` | yes |

`Final` runs `php_request_shutdown()`, which is safe precisely because the child
exits immediately afterwards. This is why `requests_per_child=1` is the default:
it gives fully correct PHP semantics, and it costs about a millisecond.

## What is still unsolved for `Reuse`

Honest list, since a partial fix presented as complete is worse than no fix:

- **The handler file must be re-executable.** This is the sharp one. A reused
  child executes the handler again with PHP's function and class tables still
  populated, so a top-level `function` or `class` declaration fatals with
  *"Cannot redeclare"* from the second request onwards:

  ```php
  // Fine under php-fpm. Fatals on request 2 of a reused phrust child.
  function helper(): string { return 'ok'; }
  echo helper();
  ```

  Declarations belong in the boot script, where they run once before any fork.
  Ordinary entry points are usually safe — Magento's `pub/index.php` and
  WordPress's `index.php` declare nothing at top level, and `require_once`
  guards the files they pull in — but anything that does declare will break.

  This is the constraint FrankenPHP avoids by requiring a worker *script* that
  declares once and then loops over a closure. phrust re-executes the file
  instead, which needs no PHP-side runtime at all; the cost is this rule.

  `requests_per_child = 1`, the default, is immune: each child runs the handler
  exactly once. `crates/phrust/tests/resilience.rs` tests both halves.

  **This rules out framework front controllers entirely.** Symfony's
  `public/index.php` does `require_once vendor/autoload_runtime.php`, and that
  file is what runs the kernel — so its second execution does nothing and the
  client gets an empty 200. Verified against a real Symfony 7 application; see
  [testing real applications](../testing-real-applications.md). phrust warns at
  startup whenever children are reused.

- **A status code set by one request survived into the next**, because
  `sapi_activate()` reinitialises the header list but not
  `http_response_code`. Fixed, and guarded by a test that also checks headers
  do not leak.

- **Shutdown functions and destructors do not run.** Applications relying on
  `register_shutdown_function()` for flushing or logging will not see it fire.
- **Other module state is not reset.** Sessions were the dangerous instance and
  are handled; `setlocale`, `date_default_timezone_set`, static properties and
  any extension holding per-request state in module globals are not.
- **Request memory is not reclaimed** until the child exits, so `Reuse` trades
  memory growth for speed. `requests_per_child` is the bound, and that is what
  it is for.

Anything in this list is a reason to keep `requests_per_child=1` until the
state-reset layer exists.
