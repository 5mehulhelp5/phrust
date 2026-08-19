# Warm boot: what it is worth

phrust boots your application once in the zygote and forks a child per request,
so the bootstrap is never repeated. This page records what that is actually
worth, measured, including where it is worth nothing.

## The mechanism works

`fixtures/warm/` has a bootstrap that costs 300ms:

| | per request |
|---|---|
| `php` CLI, booting each time | 317 ms |
| phrust, fork-per-request over a warm zygote | 4 ms |

That is the design doing exactly what it claims.

## Measure it under load, not with a stopwatch

Every sequential measurement below understates warm boot, and one of them
reversed a conclusion. Serially, one worker boots while the others idle and the
client never sees it. Under concurrency every worker boots on every request, so
the cost stops being latency you can hide and becomes throughput you do not
have.

On Magento with four workers and `ab -k -c4`, warm boot is worth about **12%**
throughput (270 vs 242 req/s, three runs each, non-overlapping). Measured one
request at a time it looked like 1 ms — nothing.

An intermediate single run suggested +48% and a p99 collapse from 44 ms to
15 ms. That was noise: a 300-request run reversed its own ordering on repeat.
Three runs of 400 with medians is the minimum that says anything.

## On Symfony Demo it saves nothing

Symfony 8.1 demo, `APP_ENV=prod`, opcache warm, four workers,
`requests_per_child = 1`:

| | homepage | login |
|---|---|---|
| cold — framework booted per request | 14 ms | 16 ms |
| warm — kernel booted once in the zygote | 14 ms | 15 ms |

Instrumenting a cold request explains why:

```
autoload      0.19 ms
kernel boot   0.64 ms   ← all that warm boot removes
handle        7.86 ms   ← routing, security, Doctrine, Twig
```

**The bootstrap is 0.6 ms of a 9 ms request.** There is nothing to eliminate.

Measured on its own in a fresh CLI process, `$kernel->boot()` takes 18.4 ms —
and that number is a trap. It is dominated by a cold opcache. Inside a
long-running server, where opcache has every file compiled already, the same
call costs 0.64 ms. php-fpm gets that benefit too.

## What this means

The premise "PHP rebuilds the application on every request" is true, but for a
small Symfony application on a warm opcache, rebuilding it is cheap. Warm boot
only pays where the bootstrap does substantial work that opcache cannot cache —
**executing** code rather than compiling it:

- building a large DI container graph
- merging configuration from many modules
- instantiating hundreds of objects before the first line of request handling

That is Magento's shape, not Symfony Demo's. Magento is the case this project
was started for, and it is the one that has to be measured before any claim
about warm boot is worth making.

**Magento has now been measured**, and warm boot is worth about 12% there under
load — real, but far from the order-of-magnitude the fixture suggested. phrust
as a whole remains about 1.8× slower than nginx + php-fpm on Magento; see
[benchmarks](benchmarks.md).

## The adapter

Two files, in `docs/fixtures/symfony-demo/`.

`phrust-boot.php` runs once in the zygote: autoloader, `.env`, `new Kernel`,
`$kernel->boot()`. It must not open a socket — Doctrine connects lazily inside
the request, and therefore inside a child, so each child gets its own
connection. phrust refuses to start if a socket survives the boot script.

`public/index.php` runs per request: take the kernel out of `$GLOBALS`, handle,
send, terminate. With `requests_per_child = 1` it runs once per child and the
child then exits, so a warm kernel costs nothing in isolation.

### The trap: boot-time environment is wiped

phrust rebuilds `$_SERVER` and `$_ENV` for every request, from the process
environment plus the CGI variables. That is right for request data and fatal for
anything a boot script left there: Dotenv writes `.env` into those arrays, so the
first request loses every `APP_*` value and the container throws
`EnvNotFoundException: DEFAULT_URI`.

The adapter snapshots them in the boot script and restores them per request.
Anything else a boot script puts in `$_SERVER` or `$_ENV` needs the same
treatment, or must go into the real process environment instead.
