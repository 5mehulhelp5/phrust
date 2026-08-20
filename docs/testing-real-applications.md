# Testing against real applications

phrust's own fixtures can only prove what they were written to prove. These
tests point it at software nobody wrote for it.

## Symfony

### Setup

The application is not committed — `apps/` is ignored. To create it:

```bash
docker compose run --rm dev bash -c '
  composer create-project symfony/skeleton:^7 apps/symfony --no-interaction
  cd apps/symfony && composer require symfony/security-bundle symfony/twig-bundle --no-interaction'
```

Then apply the fixture configuration in `docs/fixtures/symfony/` — an in-memory
user provider with two bcrypt-hashed users, a form login, and an admin area
behind `ROLE_ADMIN`. No database is involved, so the tests exercise
authentication and sessions without a second moving part.

```bash
docker compose run --rm dev cargo test -p phrust --test symfony_security -- --test-threads=1
```

The tests skip, rather than fail, when the application is absent.

### What is verified

| Property | How |
|---|---|
| Session isolation | Two users log in, then make 50 requests concurrently across four workers. Every response must carry the requesting user's identity, session id and roles — never the other's. The test fails if all requests land on one worker, since that would prove nothing about forking. |
| Authorization | `alice` (ROLE_ADMIN) gets 200 on `/admin`; `bob` (ROLE_USER) gets **403**; anonymous gets **302** to the login form. |
| Session fixation | A session id planted in a `Cookie` header before login must not survive authentication, and must not be authenticated afterwards. |
| Logout | After `/logout` the user is anonymous again and `/admin` is closed. |

All four hold. Symfony's own defences work unchanged through phrust — which is
the point: phrust must be invisible to the application.

### Worker mode

`symfony_worker.rs` runs the same application with the kernel booted once and
shared by every request that child serves. The worker script is installed by the
test itself, from `docs/fixtures/symfony/public/phrust-worker.php` — the same
file the documentation tells operators to copy.

```bash
docker compose run --rm dev cargo test -p phrust --test symfony_worker -- --test-threads=1
```

| Property | How |
|---|---|
| The kernel is built once | One child, twelve requests. The worker script stamps a boot id and a request counter on every response; the boot id must not change and the counter must not restart. |
| Session isolation survives a shared kernel | Two users, 25 interleaved requests each. Every response must carry the requesting user's identity and session id. This is the test that matters: the firewall and the token storage are no longer rebuilt per request, so if either kept the previous user, it shows here. |
| Authorization survives a shared firewall | `alice` (ROLE_ADMIN) gets 200 on `/admin` and `bob` gets **403**, ten times alternating — an admin request immediately before a non-admin one is what catches a token that outlived its request. |

All three hold, with one caveat worth stating plainly: they hold *because* the
worker script calls `services_resetter`. That is the application's job under
this model, not phrust's, and an application that forgets it will leak state
between requests without phrust being able to tell.

A note on writing these tests: a failed Symfony form login is also a 302 — back
to the form — so asserting the status alone proves nothing. The helper checks
where the redirect points.

### What running it found

Two real bugs in phrust, neither visible from the fixtures:

**Every response was a 500.** Symfony's Runtime calls `exit()` at the end of
each request, and the shim treated any bailout as a fatal error. A 302 redirect
became a 500. In PHP 8.5 `php_execute_script` catches the bailout itself and
returns `false` for both a clean exit and a fatal, so the two are separated by
inspecting `PG(last_error_type)` rather than by control flow.

**Status codes leaked between requests.** `sapi_activate()` reinitialises the
response header list but leaves `http_response_code` alone — a normal SAPI
begins a fresh request each time, and a reused child does not. So a 302 set by
one request was still in place for the next, and any response that did not set
a status explicitly silently inherited it.

## The warm-reuse limitation

`--requests-per-child 0` does **not** work with Symfony, and almost certainly
not with any framework front controller.

`public/index.php` does `require_once vendor/autoload_runtime.php`, and that
file is what runs the kernel. Executed a second time in the same child the
`require_once` is a no-op, nothing runs, and the client receives an **empty
200** — a silent failure, which is far worse than a loud one.

This is the same root cause as the "Cannot redeclare" constraint: a warm child
re-executes the entry file, and framework entry points are written to run once.
FrankenPHP avoids it by requiring a worker script that declares once and loops
over a closure. phrust re-executes the file instead, which is why it needs no
PHP-side runtime at all — and this is the price.

phrust now warns at startup whenever children are reused. The default,
`--requests-per-child 1`, is unaffected: each child runs the entry script
exactly once.

**What this costs today:** with fork-per-request and no boot script, phrust does
not yet save Symfony its bootstrap — each request boots the framework as php-fpm
would. Recovering that needs a boot script that warms the framework without
serving a request, plus an entry point that reuses it. That is the framework
adapter work, and it is not done.

## WordPress

Not yet attempted. It needs a database, and its admin is a set of separate entry
points rather than one front controller — which is why document-root resolution
had to come first. The pieces are in place; the work is not done.
