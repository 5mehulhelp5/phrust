# Testing against real applications

phrust's own fixtures can only prove what they were written to prove. These
tests point it at software nobody wrote for it.

CI runs `bash tests/setup-apps.sh` in a disposable checkout before the Rust
suite. It installs Symfony and Laravel, copies the fixtures and prepares
their caches. The script refuses to overwrite an existing installation. The
adapter tests replace files inside these apps, so use dedicated test copies.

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


## Laravel

### Setup

```bash
docker compose run --rm dev bash -c '
  cd apps && composer create-project laravel/laravel laravel --no-interaction
  cd laravel && cp -n .env.example .env && php artisan key:generate'
```

The worker script and the fixture routes are installed by the test itself, from
`docs/fixtures/laravel/`.

```bash
docker compose run --rm dev cargo test -p phrust --test laravel_worker -- --test-threads=1
```

### What is verified

| Property | How |
|---|---|
| The container is built once | One child, twelve requests, one boot id. |
| Session isolation through a shared container | Two users, 25 interleaved requests each. Laravel's container caches the first request it resolved; if the worker got this wrong, user two is served user one's session — silently, with a 200. |
| Logout is not stranded | An invalidated session must not survive in the shared container. |

### These tests were checked for teeth

Passing tests prove nothing until you know they can fail. Two mutations were
injected:

1. **Removing the container resets from the worker script** — tests still
   passed. The resets were redundant: Laravel's own
   `Foundation/Http/Kernel.php` rebinds the request and clears the resolved
   facade on every `handle()`. The script no longer duplicates the framework.

2. **Pinning every request to the first one captured** — a genuine cross-request
   leak. Two of the three tests failed immediately, and passed again once
   restored.

The first attempt at mutation 2 was a false negative worth recording: the
`static` was placed inside a closure written *inside* the `while` condition, so
PHP built a fresh closure each  iteration and the static reset every time. The
recipes now build the handler once, above the loop.


## WordPress

WordPress is installed for the same reason the others are: to find out what
happens, rather than to assume.

```bash
docker compose run --rm dev bash -c '
  curl -sSL https://wordpress.org/latest.tar.gz | tar xz -C apps
  curl -sSL -o apps/wp-cli.phar https://raw.githubusercontent.com/wp-cli/builds/gh-pages/phar/wp-cli.phar
  cd apps/wordpress && php ../wp-cli.phar config create --dbname=wordpress \
    --dbuser=magento --dbpass=magento --dbhost=db --force --allow-root
  php ../wp-cli.phar core install --url=http://127.0.0.1:8085 --title="phrust WordPress" \
    --admin_user=admin --admin_password=admin-secret --admin_email=admin@example.com \
    --skip-email --allow-root'
```

With the stock fixture on port 8085, run
`python3 tests/wordpress.py target/release/phrust`. It alternates between
the homepage and the default post, checks HTTP status and page content,
compares their titles, and verifies that styles remain present on every
request. The test uses request-cycle mode.

**Under worker mode it does not**, and the failure is a quiet one — see
[why there is no recipe](worker-mode.md#wordpress-why-there-is-no-recipe). The
measurement that established it is worth repeating if the recipe is ever
revisited: request the same two URLs five times alternating, in each mode, and
compare response sizes. Correct output is stable; the worker's degrades after
the first request per child.

One measurement trap to avoid, which cost an hour here: WordPress
canonical-redirects any request whose host and port do not match its configured
`siteurl`. Serving the two modes on different ports produced a 301 with an empty
body and looked exactly like a worker bug. Run both modes on the same port.


## Magento

Magento 2.4 with MariaDB and OpenSearch from `docker-compose.yml`. The tests need
`apps/magento/app/etc/env.php` to exist and the database to be reachable.

For a git checkout of magento2 there are no `repo.magento.com` credentials, so
the sample data comes from its own repository rather than `sampledata:deploy`:

```bash
git clone --depth 1 -b 2.4-develop \
  https://github.com/magento/magento2-sample-data.git apps/magento2-sample-data
cd apps/magento2-sample-data
php -f dev/tools/build-sample-data.php -- --ce-source="/work/apps/magento"
cd ../magento
php -d memory_limit=-1 bin/magento setup:upgrade
php -d memory_limit=-1 bin/magento indexer:reindex
php -d memory_limit=-1 bin/magento deploy:mode:set production
php bin/magento cache:disable full_page      # so benchmarks render, not replay
```

That yields 2,046 products on the Luma theme. `bench/magento.sh` benchmarks it
against FrankenPHP.

```bash
docker compose run --rm dev cargo test -p phrust --test magento -- --ignored --test-threads=1
```

| Property | How |
|---|---|
| The storefront serves | `/` returns 200 and a page, in `request-cycle`, with no changes to Magento. |
| Different URLs return different pages | The homepage, the login page and a missing page must differ, and the missing one must be a 404. This is the property worker mode silently breaks — see [worker mode](worker-mode.md#magento-why-there-is-no-recipe). |

The second test looks trivial and is not. Worker mode passes a naive check
because every response is a valid, complete Magento page — just always the same
one. Testing only `/` would have reported success.


### Production tuning, and what it was worth

A working `phrust.toml` for a production Magento is in
[`docs/fixtures/magento/phrust.toml`](fixtures/magento/phrust.toml).

**opcache.** phrust enables opcache but inherits the system defaults, which are
sized for a small application. Magento ships 49,878 PHP files and one page touches
about 3,700 of them at ~21 kB each:

| | default | Magento |
|---|---|---|
| `opcache.max_accelerated_files` | 10,000 | 60,000 |
| `opcache.memory_consumption` | 128 MB | 512 MB |
| `opcache.validate_timestamps` | 1 | 0 |
| `opcache.interned_strings_buffer` | 8 MB | 32 MB |

`validate_timestamps=0` removes a `stat()` per file per request and means code
changes need a restart, which is what production wants.

**Tracing JIT is on**, measured rather than assumed: eight rounds interleaved
and rotated against an otherwise identical instance, JIT ahead in **all eight**,
+6.2% mean (129.7 to 137.7 req/s). Magento does not officially recommend JIT and
the buffer barely fills — 0.78 MB of 64 MB, Magento being dynamic-dispatch and
I/O heavy — but it never lost a round. Turn it off first when chasing a segfault.

One trap, which cost a cycle here: **`php.ini` comments are `;`, not `#`.** A
`#` line invalidates the rest of the block, so every directive after it is
silently ignored while the server starts perfectly happily and reports the
defaults. phrust now warns about any line PHP will not accept as a directive.

**Static and media files.** Magento generates assets on demand and states the
rules in its own `pub/static/.htaccess`. phrust needs `[[routing.fallback]]`
tables to match them, or a request for a stylesheet is answered by the front
controller with a 40 kB HTML error page:

```toml
[[routing.fallback]]
prefix        = "/static/"
script        = "static.php"
query         = "resource"
strip_version = true

[[routing.fallback]]
prefix = "/media/"
script = "get.php"
```

`strip_version` is what makes `dev/static/sign 1` work — the default in many
installs. Signed URLs look like `/static/version1787286318/frontend/...`, and
that segment is not on disk. Measured before and after on this install with
signing on: every asset 404'd with a 39 kB HTML body; now `styles-m.css` returns
297 kB of CSS. A missing media file reaches `get.php` and comes back as an image
rather than an error page.

A missing *static* file in production mode still returns 404, and that is
correct: `StaticResource.php` refuses to generate when the mode is production
(lines 150-174), because assets are meant to be deployed. The difference is which
script decides — it is now `static.php` returning an empty 404 rather than
`index.php` rendering an error page.

**Two well-known performance modules** were installed and verified:

- `creatuity/magento2-interceptors` compiles interceptors so plugins are called
  directly rather than looked up per call. Verified structurally rather than
  taken on trust: before, 2,246 of 2,247 generated interceptors called
  `___callPlugins`; after `setup:di:compile`, none do, and each holds its plugins
  as typed properties. Note it must be enabled explicitly — `composer require`
  leaves it at `'Creatuity_Interception' => 0`. It also adds a `compiled_plugins`
  cache type, which arrives disabled.
- `vendic/module-optimize-cache-size` removes `catalog_product_view_id_`,
  `catalog_product_view_sku_`, `catalog_product_view_attribute_set_` and
  `catalog_category_view_id_` layout handles, collapsing per-entity cache keys.
  It is on by default through `etc/config.xml`; the values were also written to
  `core_config_data` so they survive a module update changing its defaults.

  Read its `RemoveHandlers` plugin before enabling it on a real store. Handles
  with a matching *database* layout update are preserved, so admin Custom Layout
  Updates keep working — but the attribute-set handle is removed unconditionally,
  with no such check, so layout XML keyed on an attribute set stops applying.

**What it was worth here: nothing measurable.** Homepage throughput before the
modules was 118.8-134.1 req/s and after 118.9-132.2, on the same harness; the
opcache tuning likewise moved nothing. That is not evidence the changes are
useless — it is evidence this benchmark does not exercise what they fix. One
cached URL never approaches the 10,000-file opcache ceiling, and the interceptor
saving is per plugin call on a page whose time goes to templates and the
database. Both changes are still right for a real store, which serves many URLs
and an admin panel. Neither was kept on the strength of a number it did not earn.
