# Configuration

Everything can be set in a `phrust.toml`, and every setting has a command-line
flag that overrides it. An unknown key is an error naming the key, not a silent
no-op — a typo in a security-relevant setting must never look like it worked.

```bash
phrust serve --config /etc/phrust.toml
phrust serve --config /etc/phrust.toml --children 32   # flag wins
```

## A complete file

```toml
[server]
listen = "0.0.0.0:8080"

[php]
# Serve a document root, or a single handler script. One or the other.
docroot = "/srv/app/public"
index   = "index.php"
# handler = "/srv/app/index.php"

# Run once in the zygote, before any fork. Must not open sockets — see
# docs/troubleshooting.md.
boot = "/srv/app/phrust-boot.php"

# Newline-separated ini overrides.
ini = "memory_limit=512M"

[routing]
discover     = true
static_files = true

[pool]
children = 16
mode     = "worker"          # or "fork-per-request"

# Optional. Unset, it follows the model: never recycle under "worker",
# once under "fork-per-request".
# requests_per_child = 500
```

Minimal is two lines:

```toml
[php]
docroot = "/srv/app/public"
```

## `[routing]` — the one worth thinking about

### `discover`

Whether a request path is looked up in the document root.

**`true`** — the path is resolved against the filesystem. An existing file is
served; an existing `.php` file runs; anything else falls through to the front
controller with `PATH_INFO` set.

Magento needs this. `pub/static.php` and `pub/get.php` are real entry points,
not routes through `index.php`, and turning discovery off makes them
unreachable.

**`false`** — nothing is probed. Every request runs the front controller,
whatever the path.

Symfony and Sylius want this. It is one fewer filesystem lookup per request, and
no file in the document root is reachable except through the application — the
smallest surface you can give a single-front-controller app.

| | `discover = true` | `discover = false` |
|---|---|---|
| `/` | front controller | front controller |
| `/wp-admin/index.php` | that script runs | front controller, `PATH_INFO=/wp-admin/index.php` |
| `/assets/app.css` | served as a file | front controller |
| `/blog/hello` | front controller, `PATH_INFO=/blog/hello` | front controller, `PATH_INFO=/blog/hello` |
| `/../Cargo.toml` | **404** | **404** |
| `/.env` | **404** | **404** |

The refusals in the last two rows are pure string checks costing no filesystem
access, so they apply in both modes. A traversal attempt never reaches your
application as `PATH_INFO`.

### `static_files`

Only consulted when `discover` is on. Turn it off when a CDN or reverse proxy
already serves assets: a request for a real file then falls through to the
application instead of being served here, while secondary entry points still
resolve.

## `[pool]`

### `direct`

Boolean, default off, worker mode only. Each child binds the listening address
with `SO_REUSEPORT` and serves its own connections; the master stays alive to
supervise but handles no requests. About 1.85× on Symfony.

The trade is that `SO_REUSEPORT` balances connections rather than requests: a
long-lived keep-alive connection stays with the child that accepted it, so an
uneven spread of connections is an uneven spread of load.

### `mode`

How a request is isolated from the next one — really, *what gets torn down*
between them. This is the setting that decides phrust's performance character.

**`worker`** — nothing is torn down. The application boots once and drives the
loop itself through `phrust_handle_request()`; only SAPI state cycles between
requests. The only model that avoids rebuilding your application, and the only
one that can beat php-fpm. Needs a worker script and an application that
tolerates its own state surviving. See [worker mode](worker-mode.md).

**`request-cycle`** (the default) — children persist and each request runs a complete
PHP request cycle: `php_request_startup`, the script, `php_request_shutdown`.
The shutdown destroys everything userland created, so an application that
assumes one request per process works unchanged. This is what php-fpm does, and
it measures **456 req/s on Magento against php-fpm's 437**.

**`fork-per-request`** — the whole process is torn down: a child is forked per request from a zygote holding a
booted application, skipping the bootstrap entirely. Costs about 1 ms per
request in `fork()` and copy-on-write faults, and requires an entry script that
tolerates being the only thing the process ever runs — which rules out Symfony's
`public/index.php` and Magento's `pub/index.php`. Worth it only when the
bootstrap is expensive enough to beat that millisecond.

A boot script has no effect in worker mode: PHP's request shutdown frees
whatever it built. phrust warns rather than silently ignoring it.

### `requests_per_child`

How many requests a child serves before exiting. **Leave it unset unless you
have a reason** — it then follows the isolation model:

| `mode` | default | why |
|---|---|---|
| `worker` | `0` — never recycle | matches php-fpm's `pm.max_requests = 0` |
| `fork-per-request` | `1` | serving exactly one request *is* that model |

Setting it to `1` under `worker` forks a child per request anyway and throws
away the only thing worker mode is for. Setting it above `1` under
`fork-per-request` reuses a warm child, which requires a re-executable entry
script — almost no framework has one — and phrust warns when you do.

A finite value under `worker` is the useful case: it bounds any leak an
application has, exactly as `pm.max_requests` does for php-fpm.

### `children`

The concurrency limit: one child serves one request at a time, exactly like a
static php-fpm pool.
