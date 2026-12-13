# Memory

## Why PSS, not RSS

RSS counts a shared page in full against every process holding it. Sum RSS
across nine processes sharing a heap and you get a number several times larger
than the machine is actually using — and for a design whose whole point is
sharing, RSS is not merely imprecise, it measures the opposite of what matters.

PSS — proportional set size — divides each page by the number of processes
mapping it. Summed across the tree, it is what the machine actually pays.

```
                 Σ RSS      Σ PSS      what it means
zygote + 8       772 MB     102 MB     eight warm applications for 102 MB
```

Both are read from `/proc/<pid>/smaps_rollup`.

## Measured, 2026-08-19

Fixture: `fixtures/memory/boot.php`, which allocates as a framework does —
60,000 objects with string and array attributes, plus a 20,000-entry service map.
Roughly 80 MB of live heap. (The `usleep` fixture used for latency work is
useless here: it allocates nothing, so there is nothing to share.)

| | Σ RSS | **Σ PSS** | sharing |
|---|---|---|---|
| 8 independent PHP processes, each booting the app itself | 773 MB | **669 MB** | 14% |
| phrust: zygote + 8 children forked from it | 772 MB | **102 MB** | **86.8%** |

The apparent footprint is identical. The real cost differs by **6.5×**.

The 14% the independent processes do share is libraries and opcache's shared
memory segment — what any two PHP processes share without copy-on-write. The
extra 73 points is the application heap itself, forked rather than rebuilt.

Put the other way: **each additional warm child costs about 10 MB instead of
83 MB.**

### What this number is not

**86.8% is a mechanism validation on a fixture, not a memory advantage over
php-fpm.** The comparator above — independent PHP processes at 14% sharing — is
the right shape for showing that `fork()` does what it claims, and the wrong one
for deciding whether phrust saves anyone memory.

On real Magento, measured in the same runs as the throughput numbers, php-fpm
workers share **64.2%** on their own, because Magento's opcache segment is large
and every worker maps it. Against that comparator the result is a tie:

| | processes | Σ RSS | Σ PSS | sharing |
|---|---|---|---|---|
| nginx + php-fpm | 4 | 250 MB | **89 MB** | 64.2% |
| phrust, warm zygote | 5 | 311 MB | **80 MB** | 74.3% |

The fixture reaches 86.8% because its heap is pure PHP objects with no opcache
contribution — precisely the part php-fpm cannot share, and precisely the part a
real application has least of. Quote 86.8% only with 64.2% beside it; on its own
it implies an advantage the Magento measurement does not support. See
[the original sharing measurements](../benchmark-history.md#2026-08-19--copy-on-write-sharing).

### Against the kill criterion

Spec §14.2 says that below 40% sharing, "the memory argument is false; stop and
rethink". Measured 86.8%, with every child having served requests. The criterion
is met with a wide margin, and `crates/phrust/tests/memory.rs` fails the build
if it ever regresses below 40%.

Passing it settles less than it looks. The criterion measures phrust's children
against each other, with no competitor in the measurement at all — so it can
confirm that copy-on-write works while saying nothing about whether it beats the
alternative. The Magento table above is the comparison that would have decided
"the memory argument is false", and it reads as a tie. The mechanism passed; the
argument it was built to defend did not.

## What the measurement is careful about

- **Every child must have served traffic.** A child that has served nothing has
  written to nothing, so it shares everything and flatters the result. The test
  drives concurrent load until it has seen at least half the children respond,
  and asserts it.
- **The heap must be real.** The test asserts the tree holds more than 200 MB
  before believing any ratio computed from it.
- **Worker processes are identified by argv, not by a command-line match.** Any
  shell running the test has the pattern in its own arguments; `pgrep -f` picks
  it up and quietly inflates the totals. Both this test and the baseline check
  `argv[0]` and `argv[1]` directly.

## The per-request leak that was there

Reported from the browser demo: PSS climbing with every request. It was real,
and it was ours.

`php_hash_environment()` zeroes `PG(http_globals)` — the six slots holding
`$_SERVER`, `$_GET`, `$_POST`, `$_COOKIE`, `$_ENV` and `$_FILES` — without
releasing what is already in them. Every SAPI in PHP gets away with that,
because the request shutdown that follows frees the whole arena. A reused child
never runs one.

```
requests_per_child = 0, measured over 1200 requests
  before the fix:  6.87 kB per request, unbounded
  after the fix:   0.00 kB per request
```

At 100 requests a second that was about 59 GB a day. The fix releases the six
slots before repopulating them, which is safe because each array is also
referenced from the global symbol table.

### Releasing request input

PHP's filter extension keeps raw copies of input for `filter_input()`. A
full PHP request shutdown releases those arrays. Previously a warm SAPI
activation overwrote the references and retained the underlying allocations.
phrust now invokes the filter extension's request shutdown hook before
reactivation, while preserving the application heap.

`tests/production.py` samples the same serving PID before, during and after
1,001 POST requests with query fields, a cookie, a form field and a file.
It checks both PHP heap usage and process PSS in request-cycle, worker,
preboot and direct configurations. The repeated requests showed flat PHP
heap usage with PHP 8.5.13 NTS on Fedora 44. These fixtures cannot establish
a memory ceiling for an application with its own caches and extensions.

`reused_fork_children_release_query_form_and_cookie_data` covers reused
forked children. `fork_per_request_zygote_memory_is_stable` measures the
zygote separately with one request per child.

### Input streams and persistent connections

The warm SAPI cycle skips full PHP resource shutdown. Reading
`php://input` can open a temporary stream backed by memory or a file.
SAPI deactivation clears the body pointer. Before that happens, phrust
closes any surviving input wrappers and releases the backing stream.
Application streams such as a separate `php://temp` cache remain open.

In-process workers also need cleanup on retirement. PHP 8.4–8.6 normally
collects persistent handles from registered threads at engine shutdown.
Phrust attaches each dedicated thread to PHP's Thread Safe Resource
Manager (TSRM) once. A worker recycle runs PHP request shutdown, releases
the persistent resource list, clears per-request buffers, then starts a
new PHP request and executes the bootstrap again. PHP module globals live
until thread exit. A persistent PDO connection can still serve many
requests in the same worker. Other PHP versions retain the detach path. The upstream lifecycle changes are documented
in [php-src #13381](https://github.com/php/php-src/pull/13381) and
[php-src #24428](https://github.com/php/php-src/pull/24428).

`tests/in_process.py` checks the PHP heap and resource count on one
unrecycled interpreter. It also checks retained input wrappers, an
application-owned stream and the number of open SQLite database handles
after 12 worker restarts. These tests require the PDO SQLite extension in
the ZTS development image.

### Why thread attachment matters

A Linux PHP 8.5.13 ZTS run that retired the application after every request
grew anonymous PSS by about 24 MiB in 60,000 recycles. Valgrind showed
additional reachable allocations from OpenSSL module configuration
during PHP thread initialization. Repeating the test with one attachment
per thread measured 6,672 KiB at the first response and 6,704 KiB after
60,000 more. The regression test `frequent_recycling` warms up for 2,000
restarts, allows less than 2 MiB growth over 10,000 more, and checks that
application state and runtime PHP settings reset on every recycle.
A short synthetic run cannot establish the behavior of other extensions
or a production workload.

### Measuring this correctly

The two reused-child growth tests subtract `Pss_File` from `Pss` to isolate
anonymous and shared memory. File-backed PSS can change when another PHP
process stops sharing a library. The separate sharing test and the release
checks still sample total PSS.

`worker_pids_of()` filters on the master's socket path, not just on the command
line. An earlier version matched every phrust zygote on the machine and so
counted the servers other tests were running concurrently, which produced a
convincing 16 kB per request that did not exist.

## What erodes sharing

Copy-on-write is not free forever. A page is shared until someone writes to it,
and PHP writes more than it looks:

- **Refcounts.** Reading a PHP array or object writes its refcount, copying the
  page it lives on. A request that walks the whole booted heap will copy most of
  it. Real requests touch a small slice, which is why sharing stays high.
- **Long-lived children.** The longer a child runs, the more of the heap it has
  touched. `requests_per_child` bounds this: a recycled child starts sharing
  everything again.
- **The garbage collector**, which touches objects it examines.

The `fork-per-request` default of `requests_per_child=1` maximizes sharing
immediately after each fork.

## Reproducing

```bash
docker compose run --rm dev cargo test -p phrust --test memory -- --test-threads=1 --nocapture
```
