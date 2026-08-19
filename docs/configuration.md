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
children           = 16
requests_per_child = 1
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

### `requests_per_child`

How many requests a child serves before exiting.

**`1`** (the default) — every request is served by a child forked fresh from
the warm zygote. State cannot leak between requests, because no state survives.
This is the only setting that works with framework front controllers: Symfony's
`public/index.php` does `require_once`, so a second execution in the same child
does nothing and returns an empty 200.

**Anything else** — children are reused. Faster, and phrust warns at startup,
because the entry script must be re-executable and almost no framework's is.
See [the warm request mechanism](internals/warm-request-mechanism.md) for what
does and does not reset between requests.

### `children`

The concurrency limit: one child serves one request at a time, exactly like a
static php-fpm pool.
