# Deploying phrust

What to put in front of it, how to stop it, what to watch, and what it will not
do for you. Written for someone putting a real site behind it.

## Put something in front of it

**phrust terminates HTTP/1.1 and nothing else.** No TLS, no HTTP/2, no HTTP/3.
That is a deliberate scope decision, not a gap waiting to be filled, and it
means phrust is not the outermost thing on a public address.

Run a reverse proxy — nginx, Caddy, a cloud load balancer — and let it own TLS,
HTTP/2 and HTTP/3 to the browser. Modern browsers require TLS for HTTP/2 anyway,
so a proxy is where those belong even for servers that implement them.

The proxy must pass through whatever your application needs to know it was
reached over HTTPS. Magento redirects to its secure base URL otherwise, and the
symptom is an endless redirect loop rather than an error:

```nginx
location / {
    proxy_pass       http://127.0.0.1:8080;
    proxy_set_header Host              $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header X-Forwarded-For   $proxy_add_x_forwarded_for;
    proxy_set_header X-Real-IP         $remote_addr;
}
```

## Choose a mode before anything else

| | use when | costs |
|---|---|---|
| `request-cycle` | you want it to work with no changes | the application's bootstrap, every request |
| `worker` | the bootstrap is expensive *and* the application resets its own state | a worker script, and state discipline |
| `fork-per-request` | perfect isolation matters more than throughput | ~1 ms fork plus copy-on-write faults |

`request-cycle` is the default and matches nginx + php-fpm. Start there, get the
site running, and only then decide whether worker mode is worth what it asks.

Worker mode is where the order-of-magnitude difference lives — measured at 7.4×
nginx + php-fpm on Magento — and it is the only mode that asks the application
to co-operate. See [worker mode](worker-mode.md).

## Stopping, and why the grace matters

```toml
[server]
shutdown_grace = 30
```

On `SIGTERM` phrust stops accepting, lets in-flight requests finish, and exits.
Set the grace above your slowest legitimate request and below your deployment's
patience.

Two rules the orchestrator has to agree with:

- **Its kill timeout must exceed `shutdown_grace`**, or it will `SIGKILL`
  phrust mid-drain and you get the abrupt shutdown you configured against.
  Kubernetes: `terminationGracePeriodSeconds` greater than `shutdown_grace`.
  systemd: `TimeoutStopSec`.
- **Take the instance out of the load balancer before signalling it.** Draining
  handles requests already in flight; it does not stop new ones arriving at a
  socket that is still in the pool.

If the grace expires with work outstanding, phrust logs how many requests it
abandoned and how long it allowed. Those are the two numbers that say whether to
raise the grace or fix the slow path.

**`pool.direct` has no drain.** The drain lives in the master's accept loop,
and direct mode takes the master out of the request path — in-flight requests
live in the children, where the master cannot see them. On a stop signal the
master ends the tree deliberately, in-flight requests included; a non-default
`shutdown_grace` is warned about at startup rather than silently ignored.
Deploying direct mode gracefully means draining at the layer that has the
connections: take the instance out of the balancer, wait, then signal.

### systemd

```ini
[Service]
ExecStart=/usr/local/bin/phrust serve --config /etc/phrust/site.toml
Restart=always
KillSignal=SIGTERM
TimeoutStopSec=45
```

### Kubernetes

```yaml
terminationGracePeriodSeconds: 45
readinessProbe:
  httpGet: { path: /ready, port: 9090 }
livenessProbe:
  httpGet: { path: /health, port: 9090 }
lifecycle:
  preStop:
    exec: { command: ["sleep", "5"] }   # let the endpoint removal propagate
```

## What to watch

```toml
[server]
status_listen = "127.0.0.1:9090"
```

`/metrics` is Prometheus text. **It is not authenticated** — bind it where only
the operator and the scraper can reach it.

| watch | because |
|---|---|
| `phrust_pool_busy` / `phrust_pool_children` | equal means saturated and requests are queueing. Nothing else can see this: by the time PHP runs, the waiting is over, so a request that queued four seconds looks instantaneous from inside the application. |
| `phrust_zygote_restarts_total` | above zero means the application crashed and was replaced. An alert, not a dashboard. |
| `phrust_request_failures_total` | dispatches that produced no response |

Pools are labelled, so a fallback or route pool saturating is distinguishable
from the default one. Restarts are labelled the same way — every zygote has its
own supervisor, and any of them can crash-loop — and the unlabelled
`phrust_zygote_restarts_total` is the **sum** across all of them, so an alert
on it fires whichever pool's application is the one crashing.

**Alert on saturation before latency.** A saturated pool is the earliest signal
that the site is running out of capacity, and it appears before response times
move, because queueing is invisible to the application.

## Sizing

Concurrency equals child count: one child serves one request at a time, exactly
like a static php-fpm pool. `children` is therefore your concurrency limit, and
`children × memory_limit` is your worst case.

Measured on Magento with a resident worker, Σ PSS: about 65 MB for one worker
and 130 MB for eight, so roughly 12 MB per additional worker beyond the first.
Measure your own before sizing a host on it.

## Constraints worth knowing before you commit

These are real and documented rather than hidden. Each has a full explanation
where it belongs.

- **`pool.direct` is not for a public address.** It takes the master out of the
  request path for a ~1.85× gain, and gives up the master's ability to absorb a
  slow client. Total-time budgets bound the exposure — 5 s idle, 10 s request
  head — but N hostile connections can still occupy N children for 10 s at a
  time. Behind a connection-buffering proxy only. It is also mutually exclusive
  with fallback and route pools, which need the master to decide; setting them
  together warns at startup and the pools are not started. A stop signal ends
  the children without a drain — see the shutdown section above.
- **`pool.preboot` refuses to start if the worker script opened a socket.** Every
  child would inherit it and their protocol streams would interleave. That is
  not a limitation to work around: it is the check working. mcube's Magento
  worker connects to Redis at boot, so preboot cannot be used with it as
  written.
- **`.user.ini` is read but not cached.** PHP caches for `user_ini.cache_ttl`;
  phrust re-reads per request, a `stat` and a small read on the hot path.
- **One worker script per pool.** An application binding an area for the life of
  a process needs `[[pool.route]]` per area — see
  [worker mode](worker-mode.md#one-worker-per-area).
- **Any `.php` under the document root executes.** There is no way to mark a
  directory non-executable, and `.htaccess` is never read — dotfiles are
  invisible by design. Apache deployments of Magento and WordPress rely on a
  `php_flag engine off` in exactly the directories the application can write to,
  and phrust does not see it. If your application accepts uploads, either keep
  them outside the document root, put a proxy in front that refuses `.php`
  under them, or configure a `[[routing.fallback]]` for that prefix — which
  serves files there rather than executing them.
- **A static file is read whole into memory before it is sent.** There is no
  ceiling and no streaming, so a large asset multiplied by concurrency is the
  master's memory. Serve big files from the proxy, or keep them out of the
  document root.
- **A worker that takes a PHP fatal keeps serving.** In the other modes the
  child exits and is replaced; a resident worker holds the booted application,
  so it does not. See
  [the failure model](internals/failure-model.md#except-in-worker-mode-where-it-does-not-exit)
  for what that costs and why `requests_per_child` matters more under `worker`.
- **Linux only.** The design depends on `fork()` semantics.

## Before you put a customer on it

- Run [`bench/soak.sh`](../bench/soak.sh) against *your* application for hours,
  not minutes. A leak of a few kilobytes a request is invisible for an hour and
  fatal overnight. The shipped configuration has been soaked for three hours at
  ~1200 req/s with no leak and no state escaping a request boundary; your
  application is not that application.
- Check the application's own log during the soak, not only response codes. A
  resident application fails by degrading quietly: WordPress under worker mode
  returned HTTP 200 with the correct page title and silently missing
  stylesheets.
- Confirm the pages are byte-identical to what your current stack serves. Every
  benchmark in this repository does that first, and it has caught more problems
  than any performance measurement.
