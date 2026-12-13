# Demos

## In a browser

A live dashboard, served by phrust itself:

```bash
docker compose run --rm --service-ports dev \
  cargo run --release -p phrust -- serve \
    --listen 0.0.0.0:8080 \
    --boot fixtures/demo/boot.php \
    --handler fixtures/demo/app.php \
    --children 4 \
    --requests-per-child 0
```

Then open <http://localhost:8080>.

Reload a few times and watch the two numbers that matter: the **boot id never
changes** while the **child pid does**. One bootstrap, many workers.

The page reads everything live from the running process, including the worker
tree's memory straight out of `/proc` — so the copy-on-write sharing figure is
measured on the spot, not quoted from a benchmark. There are forms for GET,
POST and file upload so you can watch the superglobals fill in, and a session
counter that is yours alone.

Note it runs with `--requests-per-child 0` so children stay warm and the
per-child counters move. The helper functions live in `boot.php`, not the
handler — see [the warm request mechanism](internals/warm-request-mechanism.md)
for why a reused handler may not declare functions.

## In a terminal: watch a bootstrap happen once

This demo makes the entire premise of phrust visible in about thirty seconds.

## The fixture

`fixtures/warm/boot.php` stands in for a framework bootstrap. It is deliberately
expensive:

```php
$GLOBALS['phrust_boot_id'] = bin2hex(random_bytes(8));
$GLOBALS['phrust_requests'] = 0;
usleep(300000); // 300ms, roughly a small Symfony boot
```

`fixtures/warm/handler.php` runs per request and reports what it can see:

```php
$GLOBALS['phrust_requests']++;
printf("boot_id=%s pid=%d req_in_child=%d php=%s\n", ...);
```

`boot_id` is the thesis in one variable. It is generated **during bootstrap**.
If every request reports the same `boot_id`, the bootstrap ran once and every
child inherited it.

## Run it

```bash
docker compose run --rm --service-ports dev \
  cargo run --release -p phrust -- serve \
    --listen 0.0.0.0:8080 \
    --boot fixtures/warm/boot.php \
    --handler fixtures/warm/handler.php \
    --children 4 \
    --requests-per-child 0
```

Then, from another shell:

```bash
for i in $(seq 1 8); do curl -s localhost:8080/; done
```

## What you should see

Actual output from a real run:

```
boot_id=9ef52ee6de8ce919 pid=114 req_in_child=1 php=8.5.9
boot_id=9ef52ee6de8ce919 pid=115 req_in_child=1 php=8.5.9
boot_id=9ef52ee6de8ce919 pid=116 req_in_child=1 php=8.5.9
boot_id=9ef52ee6de8ce919 pid=113 req_in_child=2 php=8.5.9
boot_id=9ef52ee6de8ce919 pid=114 req_in_child=2 php=8.5.9
boot_id=9ef52ee6de8ce919 pid=115 req_in_child=2 php=8.5.9
boot_id=9ef52ee6de8ce919 pid=116 req_in_child=2 php=8.5.9
boot_id=9ef52ee6de8ce919 pid=113 req_in_child=3 php=8.5.9
```

Read it carefully, because all three columns are saying something:

| Field | What it proves |
|---|---|
| `boot_id` identical everywhere | The 300ms bootstrap ran **once**, in the zygote, before any fork. |
| `pid` varies | Requests really are spread across separate child processes. |
| `req_in_child` climbing per pid | Children keep state between requests — this is `requests_per_child=0`. |

And the part that does not show up in the output: every one of those requests
returned in single-digit milliseconds, against a bootstrap that costs 300ms.

## The other mode

Change one flag:

```bash
--requests-per-child 1
```

```
boot_id=0d4d297ccaac1f56 pid=221 req_in_child=1 php=8.5.9
boot_id=0d4d297ccaac1f56 pid=222 req_in_child=1 php=8.5.9
boot_id=0d4d297ccaac1f56 pid=223 req_in_child=1 php=8.5.9
boot_id=0d4d297ccaac1f56 pid=245 req_in_child=1 php=8.5.9
boot_id=0d4d297ccaac1f56 pid=248 req_in_child=1 php=8.5.9
```

`req_in_child` is `1` on every line and `pid` changes on every request:
each request is served by a child forked fresh from the warm zygote, so state
cannot leak between requests — php-fpm's isolation guarantee — while the
bootstrap is still paid only once.

This is the same code path with one number changed. See
[the design](superpowers/specs/2026-08-19-phrust-design.md), §6.1.

## What this demo does not prove

Being honest about the gaps, because they are the next tasks:

- `$_SERVER`, `$_GET`, `$_POST` and cookies are not wired up yet (Task 8–10).
- Response headers and status codes from PHP are ignored (Task 9).
- No static file serving, no config file, no crash-recovery testing yet.
- The fixture is a toy. Real Magento will find problems this does not.

See the [original demo timings](benchmark-history.md#2026-08-19--walking-skeleton)
and the [current worker comparison](benchmarks.md).
