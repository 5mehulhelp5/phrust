# Benchmarks

> Numbers here are committed as measured, including the unflattering ones.
> See [the design](superpowers/specs/2026-08-19-phrust-design.md) §4 for why
> that matters: phrust's case rests on application compatibility, not on
> winning microbenchmarks.

## Where things stand

Everything below this section is a **dated lab notebook, in chronological
order**, and some of its headlines have since been withdrawn by a later, better
measurement — an earlier "30% faster on Magento" became a tie once all three
servers ran on one shared php.ini, and an earlier "39% slower" predates worker
mode entirely. Those entries stay, because a result that was believed and then
overturned is part of the record. **This table is what currently stands.** Each
row links to the run that produced it, where its caveats are.

### Magento 2.4, sample data, production mode

| workload | result | measured |
|---|---|---|
| Unmodified Magento, full page cache off — `request-cycle` against the stack a shop runs today | **136.5 req/s against nginx + php-fpm's 136.8. A tie**, ranges fully overlapping. FrankenPHP classic 73.1, about 1.87× behind both. | [2026-08-21](#2026-08-21--magento-against-the-stack-people-actually-run) |
| A resident Magento worker (mcube, unpatched), full page cache on | **957.5 req/s against nginx + php-fpm's 129.2 — 7.4×.** | [2026-08-22](#2026-08-22--a-resident-magento-worker-and-what-it-is-worth) |
| The same resident worker on both servers | FrankenPHP 1132.5, phrust 1120.9. **A tie**, 1% apart, lead changing hands. | [2026-08-22](#2026-08-22--the-same-resident-application-on-both-servers) |

**Read those two rows together.** Unmodified Magento gains no throughput from
phrust — it gains one binary instead of three services. The order of magnitude
belongs to the *resident-worker architecture*, which is application work; what
phrust contributes is running it unpatched. Stock Magento cannot be a resident
worker on any server, phrust included — see
[worker mode](worker-mode.md#what-it-asks-of-your-application).

### Symfony and Laravel

| workload | result | measured |
|---|---|---|
| Worker mode against phrust's own `request-cycle` — same binary, only the isolation model differs | Symfony **2.7×**, Laravel **2.8×** | [per framework](#worker-mode-against-request-cycle-per-framework) |
| In-process worker, four PHP threads | Shared dispatch and request preparation improved Phrust throughput by 14.6% on Symfony and 12.5% on Laravel | [matched PHP builds](#in-process-workers-on-php-859) |
| Session cleanup, optional storage | With the store off, the framework medians changed by less than 0.5% in both directions. | [worker and storage workloads](#2026-12-13-worker-session-cleanup-and-shared-storage) |
| Process-isolated phrust worker against FrankenPHP worker, same worker script | FrankenPHP **1.2–1.4× ahead** (Symfony 50,400 against 35,400; Laravel 24,400 against 20,000) | [four-way](#phrust-against-frankenphp) |
| `pool.direct` against the master relay, Symfony | **1.8×** (19,900 → 36,200); FrankenPHP 49,500, so 1.37× ahead of direct | [direct mode](#direct-mode-children-accept-their-own-connections) |

The in-process comparison uses the same PHP patch version on both servers.
The earlier process-isolated comparisons used different server configurations.
Use the paired results within each experiment when comparing servers.

### Memory

| | |
|---|---|
| Copy-on-write sharing, zygote and eight children, fixture heap | **86.8%** — against a 40% kill criterion | [sharing](#2026-08-19--copy-on-write-sharing) |
| The same on real Magento, against php-fpm | fpm shares **64.2%** by itself; Σ PSS is a tie (89 MB fpm, 80 MB phrust) | [sharing](#2026-08-19--copy-on-write-sharing) |
| `pool.preboot`, Σ PSS across 8 workers | 151 MB → **130 MB** | [preboot](worker-mode.md#pre-booting-the-zygote) |

Quote the 86.8% with the 64.2% beside it or not at all: the fixture reaches its
figure because its heap is pure PHP objects, where Magento's sharing is mostly
its opcache segment, which php-fpm maps too.

## 2026-08-19 — walking skeleton

**Fixture:** `fixtures/warm/` — a bootstrap that costs 300ms (`usleep`), and a
handler that prints one line.

**Environment:** Fedora 44 container, PHP 8.5.9 NTS, 4 children, `--release`.

| Configuration | 100 requests | Per request |
|---|---|---|
| `php` CLI, bootstrap per request | 3174ms / 10 req | **317ms** |
| phrust, `requests_per_child=0` (persistent worker) | 398ms | **3ms** |
| phrust, `requests_per_child=1` (fork per request) | 411ms | **4ms** |

### What this shows

The bootstrap is paid once rather than per request — a ~100× reduction on this
fixture. That is the entire thesis, and it holds.

More interesting: **fork-per-request costs roughly 1ms more than a persistent
worker.** That configuration gives php-fpm's isolation guarantee — no state can
leak between requests, because every request starts from a freshly forked copy
of the pristine post-boot heap — for about a millisecond. Spec §14.2 sets the
kill criterion at a p99 penalty above 5ms; the early signal is well inside it.

## 2026-08-19 — where the server actually matters

One page cannot answer "is phrust faster", because the answer depends entirely
on how much work the request does. `bench/workload/` takes its weight from the
query string, so the whole range can be measured with one fixture. Four workers
each, three interleaved rounds per point, medians.

| workload | phrust | nginx + php-fpm | ratio |
|---|---|---|---|
| empty (server overhead only) | 47,063/s | 41,434/s | **1.14×** |
| light CPU | 1,477/s | 1,445/s | 1.02× |
| 10 database queries | 7,254/s | 7,881/s | 0.92× |
| 10 queries + 20 file operations | 3,501/s | 3,437/s | 1.02× |
| 50 queries + 50 files + CPU | 763/s | 753/s | 1.01× |
| the same, served from a file cache | 46,080/s | 42,163/s | **1.09×** |

**The server is only worth measuring when it is the bottleneck.** With no work to
do, phrust is 14% ahead. As soon as a request touches MySQL the two are
indistinguishable — and the one point where phrust is *behind* sits inside the
same noise band, so it should not be read as a finding either.

The last row is the one that matters commercially. A cache hit is a cheap
request again, so the gap returns. A shop serving most traffic from a full-page
cache spends most of its requests in the regime where phrust is ~10% ahead, and
the rest in the regime where nothing distinguishes the servers.

That is the honest guidance: **phrust's efficiency shows up on cache hits and
light endpoints, and is irrelevant on the heavy uncached path.** Anyone choosing
a runtime to speed up slow, database-bound pages is solving the wrong problem —
those pages are not slow because of the server.

## 2026-08-19 — worker mode: phrust reaches parity with php-fpm

> **RETRACTED, 2026-08-21. Do not quote any number in this section.** It reports
> Magento under *worker mode*, and Magento does not run under worker mode: its
> request is a shared instance in the object manager built from the first
> request, so every later URL is served the first URL's page with HTTP 200. That
> was established the next day in `2d25e69`, after this section was written in
> `a8ad6a4`. The section's own giveaway is in the text below — "identical
> 27,201-byte responses", where the Magento homepage is 108,449 bytes. A server
> returning one small page for every URL is not doing the work being measured,
> and it is fast because of it. The `ab` harness used here was separately shown
> to be the bottleneck rather than either server; see the correction at the end
> of this document.
>
> Kept rather than deleted, because a retracted measurement is a record of how
> the mistake was possible: worker mode was measured before it was verified to
> be *correct*, and a benchmark cannot tell you that the pages were wrong. The
> current Magento measurement is the three-way run at the end of this document.

The result after making persistent workers the default, which is what php-fpm
has always done and what phrust should have done from the start.

**Correction.** This section first reported 456 against 437 and called it a 4%
win. That was measured with a Magento demo container running six children on the
same box, plus several orphaned containers. Re-measured with the box cleared and
the two servers' runs *interleaved* five times:

```
round 1   phrust 407   fpm 436        medians
round 2   phrust 457   fpm 444        phrust 429
round 3   phrust 429   fpm 430        fpm    430
round 4   phrust 415   fpm 420
round 5   phrust 443   fpm 402
```

A tie. Worker mode took phrust from 249 req/s to ~429 — a 72% improvement that
closed the entire deficit — but it does not overtake php-fpm. The table below is
the original, uninterleaved measurement and overstates phrust by a few percent.

Magento 2.4-develop, 222 modules, DI compiled, PHP 8.5.9 in all three, four
workers each, identical 27,201-byte responses. `ab -k -c4 -n400`, three runs.

| | req/s | p50 | p99 | procs | Σ RSS | Σ PSS |
|---|---|---|---|---|---|---|
| **phrust (worker mode)** | **456** | 9 ms | **11 ms** | 5 | 268 MB | 83 MB |
| nginx + php-fpm | 437 | 9 ms | 12 ms | 4 | 227 MB | **73 MB** |
| FrankenPHP (classic) | 375 | 10 ms | 15 ms | 1 | 162 MB | 162 MB |
| phrust (fork per request) | 249 | 16 ms | 18 ms | 5 | 73 MB | 24 MB |

**phrust is 4% ahead of nginx + php-fpm**, with a slightly better tail, and 22%
ahead of FrankenPHP. The runs are tight on both leaders (452/461/456 against
437/435/439), so the lead is real — but it is a lead, not a rout. Memory is 83 MB
against fpm's 73 MB; fpm still wins there, and its four processes to our five
explain part of it.

### What changed

Nothing about the HTTP layer, the SAPI, or the protocol. Only how a request is
isolated from the next one.

The original default forked a child per request, so that no state could survive
and unmodified applications would work. That reasoning was sound and the cost was
never measured: **1.07 ms per request**, which turned out to be the entire
deficit against php-fpm.

php-fpm solves the same problem for free by cycling the *request* rather than the
*process*. `php_request_shutdown()` destroys everything userland created — which
is why Magento's area code and Symfony's `require_once` state simply vanish
between requests there. phrust had that call from the first week and only used it
when a child was about to exit.

Worker mode calls it every request. Children persist, no fork happens on the
request path, and phrust's server layer — measured at 36,062 req/s against
nginx + php-fpm's 24,218 on pure overhead — finally shows through.

### The two models, and when each is right

| `[pool] mode` | isolation by | pays | use when |
|---|---|---|---|
| `worker` (default) | PHP's request shutdown | bootstrap per request | almost always |
| `fork-per-request` | a fresh process | ~1 ms fork and copy-on-write | the bootstrap is very expensive *and* the entry script tolerates being the only thing that runs |

On Magento the bootstrap is ~2.6 ms and the fork ~1 ms, so neither dominates —
which is why the two models measured within 10% of each other before, both below
fpm. Worker mode wins because it removes a cost without adding one.

## 2026-08-19 — what worker mode would be worth on Magento

The measurement that explains why every runtime in this comparison is stuck at
roughly the same throughput, and what the prize is for escaping it.

Magento forbids a second launch in one process — `Area code is already set`.
That guard is a single private property, so reflection can clear it far enough
to time what a warm worker *would* cost. This is a ceiling measurement, not a
way to run Magento.

```
require bootstrap.php :   54.3 ms
Bootstrap::create     :   94.0 ms
launch #1             :  180.2 ms
launch #2             :    1.1 ms
launch #3             :    0.9 ms
launch #4             :    0.7 ms
launch #5             :    0.8 ms
```

**A second launch in a warm process costs ~1 ms.** In the server, where every
request is a fresh process with warm opcache, `handle` costs 10 ms. That ~10×
gap is what worker mode would recover, and no runtime in this comparison can
currently take it.

Compare **10 → 1**, not 180 → 1. The 180 ms first launch is a cold-opcache CLI
process; php-fpm never pays that.

### Why the benefit is application-dependent

| | per-request bootstrap in a warm server | worth warming? |
|---|---|---|
| Symfony Demo | 0.64 ms of a 9 ms request | no |
| Magento, 222 modules | ~9 ms of a 14.7 ms request | yes, ~10× |

The saving is whatever the application rebuilds per process that opcache cannot
cache — config merged across modules, plugin and interceptor lists, the DI graph,
hundreds of objects instantiated before routing starts. It grows with module
count. That is why FrankenPHP's worker mode is its headline feature, and why it
buys nothing on a small Symfony app.

### What it is not

- **Not a working system.** Resetting the area code by reflection is not a state
  reset. A real one must also handle the request and response objects, the
  registry, sessions, and whatever 222 modules cached in memory. Correctness is
  entirely unverified.
- **Best case.** Same URL repeatedly, so the full page cache hits every time and
  every in-memory cache is warm.

### What it means for each runtime

**FrankenPHP** would capture this ~10× through worker mode, which is exactly what
it is for — but Magento cannot use worker mode, so what a Magento shop gets today
is classic mode, measured below at 11% *behind* nginx + php-fpm.

**phrust** chose fork-per-request precisely so state reset would be unnecessary.
That works, and it costs 1.07 ms per request — but it also caps phrust near
php-fpm forever, because every request starts a fresh process and pays the ~9 ms
of first-launch work. The 10× is available only to whoever solves state reset.

## 2026-08-19 — Magento: php-fpm vs FrankenPHP vs phrust

The full comparison. Same Magento 2.4-develop, 222 modules, DI compiled, **PHP
8.5.9 in all three** (FrankenPHP v1.12.7 bundles the same version phrust embeds),
four workers each, opcache verified active everywhere, all returning identical
27,201-byte responses. `ab -k -c4 -n400`, three repetitions, medians.

| | req/s | p50 | p99 | procs | Σ RSS | Σ PSS |
|---|---|---|---|---|---|---|
| **nginx + php-fpm** | **426** | 9 ms | 13 ms | 4 | 228 MB | **73 MB** |
| FrankenPHP (classic) | 378 | 10 ms | 14 ms | 1 | 161 MB | 161 MB |
| phrust (warm zygote) | 259 | 15 ms | 18 ms | 5 | 310 MB | 87 MB |
| phrust (cold) | 239 | 17 ms | 18 ms | 5 | 73 MB | 25 MB |

**php-fpm wins on throughput and on memory.** The oldest, least interesting
stack in the comparison is the best on both axes.

Three things worth drawing out.

**FrankenPHP does not beat php-fpm either** — 378 against 426, about 11% behind.
In classic mode it re-executes `index.php` per request exactly as fpm does, so
there is nothing structural for it to win with. Its advantage is worker mode,
and Magento cannot use worker mode: `Area code is already set` on the second
launch in a process. The same wall phrust hit.

**Threads are not automatically cheaper than processes.** FrankenPHP runs PHP in
threads inside one process and pays 161 MB. php-fpm's four separate processes
pay 73 MB, because they share a large opcache segment and a single process has
nothing to share it with. The premise that phrust's copy-on-write sharing is a
decisive memory advantage does not survive this table either — 87 MB against
fpm's 73 MB.

(phrust cold's 25 MB is not an advantage: with `requests_per_child = 1` and no
boot script, children are recycled constantly and an instantaneous sample
catches short-lived processes. It measures churn.)

**The honest position.** On Magento today, phrust is 39% slower than nginx +
php-fpm and uses slightly more memory. Both deficits trace to fork-per-request
costing ~1.07 ms (measured below), which buys isolation that php-fpm gets for
free by simply never sharing state in the first place.

What would change the picture is the one thing neither phrust nor FrankenPHP can
currently do with Magento: keep a worker warm across requests. That needs a
worker-mode contract and per-request state reset, and it is the only remaining
path to a throughput argument.

## 2026-08-19 — what fork-per-request actually costs

Same warm 101 MB Magento zygote, a handler that does identical, realistic work
and is re-executable, so both process models can be measured on equal footing.

| | req/s | p50 |
|---|---|---|
| phrust, fork per request | 843 | 5 ms |
| phrust, persistent worker | **8,320** | 0 ms |
| nginx + php-fpm | **8,457** | 0 ms |

**Fork-per-request costs about 1.07 ms per request** on this heap
(1/843 − 1/8320). That closes the Magento gap: fork itself is 0.5 ms, the rest
is copy-on-write faults as the request writes to inherited pages, and the whole
1.55 ms deficit against php-fpm is accounted for.

Two conclusions, and the second corrects an earlier claim on this page.

**Fork-per-request is a 10× tax at realistic heap sizes.** It buys perfect
isolation — nothing survives a request — but it is not free, and the cost grows
with the size of the warm heap the design exists to create.

**A persistent worker matches php-fpm here; it does not beat it.** The 50% lead
measured earlier (36,062 against 24,218) was on a script doing no work, where
server overhead is the whole measurement. Once a request does real work the two
converge, because re-executing a small script is cheap for fpm too.

So phrust beating php-fpm on a real application needs **both**: persistent
workers *and* warm boot. Warm boot alone is worth ~12% and fork-per-request
costs more than that. Persistent workers alone reach parity. Only together is
there a reason to prefer phrust on throughput — and persistent workers are
exactly what Magento (`Area code is already set`) and Symfony (`require_once`)
prevent without a worker-mode contract and per-request state reset.

## 2026-08-19 — chasing the Magento gap, and three wrong answers

Recorded because the wrong turns are the useful part. Each hypothesis was
plausible, each was tested, and the first three were wrong.

**Hypothesis 1: opcache is not working under phrust.** A probe reported
`cached_scripts=0, hits=0, misses=7`. Wrong — the probe file had just been
written, and opcache refuses to cache anything modified within
`opcache.file_update_protection` (2 s). Re-measured: Magento under phrust has
2,516 cached scripts and 3,382 hits. Opcache works.

**Hypothesis 2: php-fpm reuses database connections and phrust cannot.** Wrong.
Plain PDO opens a connection per request under fpm too. The fresh-child penalty
is real but small: 0.95 ms against 0.20 ms.

**Hypothesis 3: the fork rate is the throughput ceiling.** A synthetic
benchmark — `fork()` with a malloc'd, fully-touched buffer — gave 226 forks/s at
300 MB, next to a measured 242 req/s. The agreement was a coincidence. The
zygote, instrumented to time its own forks, reports **487–504 µs, a ceiling near
2,000 forks/s**, against 276 req/s achieved. Fork accounts for 0.5 ms of a
3.6 ms request.

The synthetic test was a bad model twice over. One contiguous anonymous buffer
is the best case for huge pages, which is why `MADV_HUGEPAGE` cut its fork cost
16× while `USE_ZEND_ALLOC_HUGE_PAGES=1` moved real Magento throughput by 4%
(276 → 287 req/s). The zygote's 101 MB is only 21 MB private-dirty; the rest is
shared opcache memory and file-backed mappings that fork already handles
cheaply.

**What is left.** Per request: phrust 3.62 ms, php-fpm 2.07 ms, of which fork is
0.50 ms. About 1 ms is unaccounted for, and the most likely candidate is the
other half of copy-on-write: every inherited page the request *writes* costs a
fault and a copy. That cost is inherent to fork-per-request, it grows with how
much of the warm heap a request touches, and huge pages make it **worse** — a
2 MB copy per fault instead of 4 KB. Which would explain the 4%.

Not yet confirmed. It is the next thing to measure, with page-fault counters
rather than another proxy.

## 2026-08-19 — where phrust's overhead actually is

Run to check the Magento comparison was fair. It was, and it was measuring
something other than what it appeared to.

A script that does nothing but `echo`, so only the server's own machinery is on
the clock. Four workers each side, `ab -k -c4 -n800`.

| | req/s |
|---|---|
| nginx + php-fpm | 24,218 |
| phrust, fork per request | **4,044** |
| phrust, children reused (no fork) | **36,062** |

Two things follow, and they point in opposite directions.

**phrust's HTTP and IPC layer is fast** — 36,062 against nginx + php-fpm's
24,218, about 50% ahead. Embedding PHP, the master/child protocol, the unix
socket hop: none of that is the problem.

**`fork()` on the critical path costs 9×** — 36,062 down to 4,044, on a *tiny*
zygote. On Magento the zygote holds ~300 MB and the fork is far more expensive.

Serving 40 concurrent requests used 40 distinct children with
`requests_per_child = 1` and 4 with reuse, confirming the only difference is how
many forks are paid for; both configurations use every worker.

So the Magento result below is not a verdict on the architecture. It is the cost
of forking a large process on every request, against a server that forks
nothing. The **pre-forked ready pool** (spec §6.2, plan Task 12) exists to move
that off the request path and has not been built:

> Fork cost becomes background CPU rather than latency.

It was deferred as an optimisation. This measurement says it is not one.

## 2026-08-19 — Magento against nginx + php-fpm

The comparison that matters, and phrust loses it.

**Setup.** Magento 2.4-develop, 222 modules, DI compiled, opcache warm, full page
cache on, storefront homepage (27 KB). Four workers on each side —
`pm.max_children = 4` for php-fpm, `--children 4 --requests-per-child 1` for
phrust. `ab -k -c4 -n400`, three repetitions, medians reported.

| | req/s | p50 | p99 | runs |
|---|---|---|---|---|
| **nginx + php-fpm** | **482** | **8 ms** | **9 ms** | 482, 484, 308 |
| phrust, warm zygote | 270 | 15 ms | 17 ms | 270, 263, 283 |
| phrust, cold | 242 | 16 ms | 19 ms | 238, 250, 242 |

**nginx + php-fpm is about 1.8× faster than phrust.**

Warm boot is worth roughly **12%** (270 vs 242), and the runs do not overlap, so
that difference is real — but it is a fraction of what an earlier single-run
measurement suggested. See [warm boot](warm-boot.md).

### Memory, measured in the same runs

| | processes | Σ RSS | Σ PSS | sharing |
|---|---|---|---|---|
| nginx + php-fpm | 4 | 250 MB | **89 MB** | 64.2% |
| phrust, warm zygote | 5 | 311 MB | **80 MB** | 74.3% |

Essentially a tie, and this is the second expectation the measurement broke.
php-fpm workers share **64%** on Magento, because Magento's opcache segment is
large and shared by every worker. The 86.8%-versus-14% gap measured on
`fixtures/memory/` was on a fixture whose heap is pure PHP objects with no
opcache contribution — not representative of a real application.

(The 17 MB reported for phrust cold is not an advantage. With
`requests_per_child = 1` and no boot script, children are recycled constantly, so
an instantaneous sample catches short-lived processes. It measures churn, not
resident cost.)

### Why phrust is behind, and what is not built yet

Per request, phrust does work php-fpm does not:

- **`fork()` on the critical path**, of a zygote holding ~300 MB of booted
  Magento. The pre-forked ready pool exists to move this off the hot path. **Not
  built** (plan Task 12).
- **A fresh unix connection per request** to the worker socket. Connection
  pooling. **Not built** (plan Task 13).
- One IPC hop, which threads-in-one-process designs avoid.

So this is unoptimised phrust against a mature server, and the two missing
pieces are exactly the ones deferred as optimisations. That accounts for some of
the gap. It does not excuse the number, and the number is what stands until
those are built and re-measured.

### What this does not measure

- Concurrency of 4 against 4 workers. phrust's crash isolation and the
  behaviour of both under overload are not exercised here.
- One cached page. An uncached Magento request is far heavier and the balance
  may differ.
- FrankenPHP is still not in this comparison.

## 2026-08-19 — copy-on-write sharing

Fixture: `fixtures/memory/boot.php`, ~80 MB of live heap (60,000 objects plus a
20,000-entry service map), which is the shape a framework bootstrap leaves
behind.

| | Σ RSS | **Σ PSS** | sharing |
|---|---|---|---|
| 8 independent PHP processes, each booting the app | 773 MB | **669 MB** | 14% |
| phrust: zygote + 8 children | 772 MB | **102 MB** | **86.8%** |

Identical apparent footprint; **6.5× less real memory**. Each additional warm
child costs about 10 MB rather than 83 MB.

Spec §14.2's kill criterion was 40% sharing. Measured 86.8%, with every child
having served traffic. See [memory](internals/memory.md) for why PSS is the only
honest metric and what erodes sharing over time.

**Read this next to the Magento measurement above, not on its own.** There,
php-fpm workers share 64.2% without any help from `fork()`, and Σ PSS comes out
a tie. This fixture reaches 86.8% because its heap is pure PHP objects with no
opcache segment — the one part php-fpm cannot share. The number proves the
mechanism works. It does not show a memory advantage over php-fpm, and quoting
it without 64.2% beside it implies one.

### What this does NOT show

Being explicit, because a 100× headline invites over-reading:

- **The fixture is a toy.** A 300ms `usleep` is not a 300ms Magento bootstrap.
  `usleep` allocates nothing, so the forked heap here is tiny.
- **`fork()` cost scales with page-table size**, and page tables scale with RSS.
  Magento's ~200–400MB heap will cost meaningfully more than this fixture's.
  The 1ms delta is a floor, not a prediction.
- **These timings include `curl` process spawn**, roughly 1–2ms per request.
  Real server latency is lower than the table shows. This makes the phrust rows
  pessimistic and the comparison conservative, which is the right direction for
  a number we are quoting in our own favour.
- **No ready pool yet** (plan Task 12). Fork is currently on the critical path,
  so the fork-per-request row should improve.
- **Nothing is compared against FrankenPHP or php-fpm yet** (plan Task 20).
  Until that exists, no claim about being faster than the alternatives is
  supported by anything here.
- **The memory comparison is against independent PHP processes, not php-fpm.**
  fpm workers are also independent processes that each boot the application, so
  the shape is right, but fpm's own overhead is not in the number.


## Worker mode against request-cycle, per framework

`bench/worker-gain.sh <app-root> <path>` — four workers each, `ab -n 1000 -c 8`,
the two modes interleaved on the same box and warmed first, `APP_ENV=prod`.

| | worker | request-cycle | gain |
|---|---|---|---|
| Symfony 7.4 (`/`) | **11,375 – 11,617** req/s | 4,183 – 4,332 | 2.7× |
| Laravel 13 (`/up`) | **7,993 – 8,406** req/s | 2,640 – 3,021 | 2.8× |

Measured against phrust's own php-fpm-equivalent mode rather than a different
server — same binary, same application, same worker count, so the isolation
model is the only variable.

Earlier Symfony figures in this document's history were taken with `-c 4` from
the host rather than `-c 8` in the container, and read higher in absolute terms.
The ratio held at 2.7–3.0× across every variation, which is the number worth
carrying; the absolutes are not comparable across harnesses and should not be
quoted as though they were.

The boot-id control matters as much as the throughput: 4 distinct kernels across
12 requests under worker mode, one per child, against 12 under request-cycle.
Without that, a throughput number proves only that something got faster.

`APP_ENV=prod` was verified to actually reach PHP (`getenv`) rather than assumed
— phrust rebuilds the superglobals per request, so an environment variable
surviving into the application is a claim that needs checking, not a given.


## phrust against FrankenPHP

`bench/four-way.sh <app-root> <path>` runs both servers side by side: same
application, the **same worker script**, same worker count, same PHP 8.5, release
builds both, each warmed until its throughput stops climbing. The shipped worker
scripts end with

```php
$loop = function_exists('phrust_handle_request')
    ? 'phrust_handle_request'
    : 'frankenphp_handle_request';
```

so the file under test is literally the same one in both servers.

### Four workers each, `oha -c 64`

| | phrust worker | phrust request-cycle | FrankenPHP worker | FrankenPHP classic |
|---|---|---|---|---|
| Symfony 7.4 | 35,400 | **5,600** | **50,400** | 4,800 |
| Laravel 13 | 20,000 | 3,730 | **24,400** | 3,870 |

### Where the time goes

FrankenPHP's worker is **1.2× to 1.4× faster** than phrust's, and the reason is
not PHP. Sampling CPU inside the phrust container under load, eight children:

```
master     206%   ← two full cores, doing nothing but relaying
children    75% each  ← idle a quarter of the time, waiting on the master
zygote       0%
```

phrust's master accepts the connection, parses HTTP, opens **a new Unix socket
per request** (`pool.rs` still carries the TODO that says so), encodes a frame,
waits, decodes the response, buffers the whole body, and writes it out. That work
costs more than two cores at eight workers, and while it happens the child that
just finished has nothing to do. FrankenPHP's workers are threads inside the Go
HTTP server and never cross a process boundary at all.

The gap is therefore largest where PHP does least: on a worker script that only
echoes `ok`, FrankenPHP is 1.32× ahead (125,500 against 94,800 at four workers).
On Laravel, whose per-request work is heavier, it narrows to 1.22×. The overhead
is roughly fixed per request, so it matters less the more your application
actually does.

**phrust wins the php-fpm-equivalent comparison**: `request-cycle` beats
FrankenPHP's classic mode on Symfony (5,600 against 4,800) and is level on
Laravel. It is only worker mode where phrust is behind.

### What would close it

In descending order of expected effect, none of it speculative about *where* the
time goes since the profile above says plainly:

1. **Let children accept connections directly** (`SO_REUSEPORT`), taking the
   master out of the request path entirely. In worker mode PHP owns routing, so
   the master is not needed to dispatch; the kernel load-balances and each child
   pulls its own work instead of waiting to be pushed. This is the one that
   removes the 206%.
2. **Pool the master-to-child connections** rather than `connect()`ing per
   request — already a TODO in `pool.rs`.
3. **Stop buffering the whole response body in the master** before relaying it.
4. **`auto_globals_jit`**: phrust must run with it off, because with it on
   `$_SERVER` is never populated in a worker (measured: `uri=MISSING` on every
   request). FrankenPHP runs with it on. Fixing this means activating PHP's
   auto-globals per request the way the engine intends rather than rebuilding all
   six eagerly.

None of that is physics. FrankenPHP's threads-in-one-process model is inherently
cheaper than inter-process messaging, but phrust does not have to keep the master
in the hot path to get process isolation — which is what buys a crashed child
not taking the server with it, and a non-thread-safe PHP build.

### A correction, and a lesson about instruments

Earlier revisions of this document reported these numbers from `ab`, and said the
gap at eight workers was 5%. That was wrong. `ab` is single-threaded and became
the bottleneck long before either server did: it capped both at around 50,000
req/s no matter the concurrency or worker count, which flattened a real 66-85%
gap at eight workers into an apparent 5%. Re-measured with `oha`, which drives
load from several threads, the gap widens with worker count rather than closing —
the opposite of what was published.

The tell was there to be read and was not: FrankenPHP's throughput had barely
moved between four and eight workers, and the conclusion drawn from that was
"FrankenPHP saturates the machine with half as many workers". The real
explanation was that the client had saturated, not the server. Any benchmark
whose numbers stop responding to the variable being changed is measuring the
instrument.

`bench/four-way.sh` now uses `oha` and warns loudly if it has to fall back.


## Direct mode: children accept their own connections

`pool.direct = true` under worker mode has every child bind the listening
address with `SO_REUSEPORT`. The kernel hands each connection to one of them, so
a child pulls its own work instead of waiting for the master to push it, and a
request never crosses a process boundary.

Symfony `/whoami`, four workers, all three servers running at once, measured in
interleaved rounds with the order rotated (see below for why that matters):

| | req/s |
|---|---|
| phrust worker, master relay | 19,900 |
| phrust worker, **direct** | **36,200** |
| FrankenPHP worker | 49,500 |

Direct mode is worth about **1.8×**, and the profile shows why. Under the
master relay:

```
master     62%   children 53% each
```

Under direct mode:

```
master    0.1%   children 72% each
```

The master goes idle and the children get the CPU it was using. The work did not
vanish — a child now parses its own HTTP — but the copying, framing and
`connect()` per request did.

FrankenPHP remains about 1.37× ahead of direct mode. What is left is not a
process boundary any more; the likely remainder is a hand-written HTTP/1.1 parser
against Caddy's, `auto_globals_jit=0`, and `SO_REUSEPORT` balancing *connections*
rather than requests — a keep-alive client that lands unevenly leaves one child
busier than another, where FrankenPHP's threads all pull from one queue.

### Why these are measured interleaved, and rotated

The 6% figure an earlier revision reported for direct mode was a measurement
artefact, and the cause is worth writing down because it will happen again.

This machine's cores swing between 1.9GHz and 5.2GHz under sustained load, with
thermal zones reaching 88C. Throughput therefore depends on *when* in a run a
server is measured, not only on the server. Measured in a fixed order, whichever
went first got the cool CPU: a 1.8x difference read as 1.0x, and a sequence of
eight rounds against one server declined from 35,000 to 23,000 req/s with no
change to the server at all.

Two things were tried and rejected as explanations before landing on this one.
File descriptors were checked and stay flat, so the master's `connect()` per
request is not leaking. Core count was checked with `taskset`, and neither mode
cares much: the master relay measured 19.6k, 25.0k and 21.3k on twelve, six and
four cores, direct 33.2k, 36.7k and 32.7k. The master is not starved of cores —
it is simply slower.

So `bench/four-way.sh` runs every server at once and rotates which is measured
first each round. Under that discipline five consecutive rounds agree within 5%:

| | req/s |
|---|---|
| phrust worker, master relay | 17,800 - 21,100 |
| phrust worker, direct | 34,700 - 36,800 |
| FrankenPHP worker | 48,300 - 49,900 |

One reading is left unexplained: a single run of the master relay alone reached
35,000 req/s, which nothing since has reproduced. It is recorded here rather than
dropped, because a number that cannot be reproduced is a reason to distrust the
harness, not to quote the number.


## Magento 2.4, sample data, production mode, no full page cache

The workload phrust exists for, with the cache that would hide it turned off.
Magento 2.4-develop with the sample catalogue (2,046 products), `deploy:mode:set
production`, and `cache:disable full_page` so every request renders the page
rather than returning a cached copy.

Neither server has a worker recipe for Magento — see
[worker mode](worker-mode.md#magento-why-there-is-no-recipe) — so this compares
the modes Magento can actually use: phrust's `request-cycle` against FrankenPHP's
classic mode. Four workers each, `oha -c 8`, rotated order.

| round | phrust request-cycle | FrankenPHP classic |
|---|---|---|
| 1 | 118.8 | 101.3 |
| 2 | **134.1** | 97.6 |
| 3 | 130.6 | 96.1 |
| 4 | 128.2 | 100.2 |

**phrust is about 30% faster**, and it is ahead in every round.

Both servers were checked to be doing the same work before the numbers were
believed: each returns a byte-identical 108,073-byte homepage, and phrust still
returns the whole page under load rather than a short error one.

Worth putting beside the Symfony result, where FrankenPHP is 1.37x ahead in
worker mode. Different workloads reward different things: at ~130 req/s a Magento
page spends its time inside PHP, so the per-request server overhead that decides
the Symfony benchmark is lost in the noise, and what is left favours phrust's
model. The server only matters when the server is the bottleneck.

## 2026-08-21 — Magento against the stack people actually run

Every earlier Magento comparison on this page is phrust against FrankenPHP.
nginx + php-fpm — the stack a Magento shop runs today, and the winner of the
older three-way tables — was missing from `bench/magento.sh` entirely, so the
"30% faster" headline was measured against the alternative nobody is migrating
from.

All three now run at once, rotated, on **one shared php.ini**. That last part was
also missing: phrust previously ran on the container defaults (opcache 128 MB,
`validate_timestamps=1`, no JIT) and FrankenPHP on its own bundled ones, so the
comparison contained a tuning difference nobody had noticed. The script now
writes a single ini, points all three at it, and **verifies through the servers
themselves** with a probe page rather than trusting the environment variable.

Magento 2.4-develop, sample data, production mode, `cache:disable full_page`,
four workers each, `oha -c 8`, ten rounds with the order rotated. All three
returned the identical 108,448-byte homepage.

| | req/s (median) | range |
|---|---|---|
| phrust `request-cycle` | **136.5** | 132–141 |
| nginx + php-fpm | **136.8** | 127–141 |
| FrankenPHP classic | 73.1 | 69–76 |

**phrust ties nginx + php-fpm.** The ranges overlap completely and the lead
changed hands between runs; there is no throughput claim to make here in either
direction. FrankenPHP classic is about 1.87× behind both.

That is the honest headline, and it is a smaller claim than the one it replaces.
What a Magento shop gains by moving from nginx + php-fpm to phrust is one binary
instead of three services, not requests per second.

### The ini does not explain FrankenPHP's number — a claim withdrawn

An earlier revision of this section said pinning the shared ini made FrankenPHP
slower — 73 req/s tuned against 90 on its own bundled one — and called it
reproducible. **That claim is withdrawn.** It was based on two three-way runs
against one control run, never on a controlled test.

`bench/frankenphp-ini-bisect.sh` runs the controlled test: FrankenPHP alone, one
directive changed at a time, each variant verified to be serving the real
108,448-byte page.

| | native | tuned | `validate_timestamps=1` | no JIT buffer | opcache 128 MB |
|---|---|---|---|---|---|
| round 1 | 107.9 | 108.0 | 101.5 | 108.0 | 109.9 |
| round 2 | 101.4 | 110.6 | 102.6 | 105.7 | 100.0 |

**No directive accounts for anything.** The spread between variants is no larger
than the spread within one variant across rounds. Opcache sizing,
`validate_timestamps` and the JIT buffer are all irrelevant here.

What that leaves genuinely unexplained is the *level*: FrankenPHP measures ~105
req/s alone and 73–90 inside `bench/magento.sh`, where three servers are resident
at once even though only one is under load at a time. That is an environment
effect — three Magento instances each holding a 512 MB opcache is a different
machine from one — and it applies to whichever server is being measured, so it
does not disturb the phrust-against-php-fpm comparison, which is made within a
single run. It does mean **no absolute number on this page transfers between
harnesses**, only the ratios inside one.

FrankenPHP's bundled PHP does report `jit=off` regardless of what the ini asks,
so leaving JIT on would give phrust and php-fpm something FrankenPHP cannot have.
`JIT=disable` remains the fair setting and the table above uses it.

### A compatibility gap the probe found

php-fpm reported `memory_limit=756M` where phrust and FrankenPHP reported 2G.
The 756M comes from Magento's own `pub/.user.ini`, which also sets
`max_execution_time = 18000` and `session.auto_start = off`. **phrust does not
read `.user.ini` at all** — there is no `PHP_INI_PERDIR` handling in the
codebase. An application whose settings live there gets different behaviour under
phrust than under php-fpm, which matters more than the numbers on this page for a
project whose stated advantage is compatibility.

## 2026-08-21 — Magento in worker mode: correct, and leaking

`docs/worker-mode.md` said Magento could not run in worker mode without changing
how Magento builds its object manager. It can: snapshot `_sharedInstances` after
boot and restore it before each request, so the request object is rebuilt from
the current `$_SERVER` instead of being reused. Ninety lines, no Magento changes.
See `docs/fixtures/magento/phrust-worker-spike.php`.

**Correctness passes.** Twelve rounds over four URLs against `request-cycle`,
comparing title, status and byte size — every URL matched, no size drift. Four
distinct boot ids across twenty requests with four children: one boot each.

**Memory fails.** Ten consecutive rounds at ~200 req/s, both modes measured with
the same RSS function over the same processes:

| round | worker req/s | worker RSS | request-cycle req/s | request-cycle RSS |
|---|---|---|---|---|
| 1 | 231 | 11.1 GB | 138 | 364 MB |
| 3 | 200 | 20.7 GB | 140 | 365 MB |
| 6 | 181 | 32.8 GB | 135 | 365 MB |
| 7 | 211 | 24.5 GB ← child died | 140 | 48 MB |
| 10 | 229 | 31.8 GB | 140 | 366 MB |

About 2 MB retained per request, with throughput sagging as it grows and
recovering when a child is recycled. `request-cycle` is flat on both axes, which
is what makes the worker column believable rather than a broken measurement.

The cause is not mysterious: dropping our reference to what a request built does
not make it garbage, because objects retained from boot still point into it. It
is the problem Magento's `Resetter` and its `WeakMap` exist to solve. The next
attempt decorates the production `FactoryInterface` to register every instance
with a `Resetter` and calls `_resetState()` between requests.

Recorded here rather than left in a branch because the previous conclusion —
that this needed Magento itself to change — was wrong, and the correction is
worth more than the experiment.

### A third lesson about instruments: a harness that cannot fail

`ab` being the bottleneck, and thermal drift, were both caught because the
numbers looked wrong. This one looked wrong in the other direction, which is
more dangerous.

A first version of `bench/frankenphp-ini-bisect.sh` reported **1.2 million req/s**
for a Magento homepage, identically across all four ini variants.

The cause turned out to be one line. It wrote the Caddyfile with

```
frankenphp { num_threads 4 }
```

on a single line, which Caddy rejects — *"Unexpected next token after '{' on
same line"*. FrankenPHP never started, and `oha` against a closed port counts
failed connections as requests. The script had been measuring the speed of
`ECONNREFUSED`. `bench/magento.sh` writes the same block across three lines,
which is the only reason it works there.

The tell was that all four variants agreed to four significant figures — a
result with no variance is a result with no measurement in it. Had the numbers
been merely *implausible* rather than absurd, or had the variants differed a
little, it would have been quotable. Note also that the first symptom pointed at
the wrong culprit: the obvious reading was "the readiness timeout is too short",
and lengthening it would have produced the same nonsense more slowly.

So both Magento harnesses now **abort** rather than report:

- every server must return HTTP 200 and a page of at least 50,000 bytes (the
  homepage is ~108,000) before any measurement is taken;
- in the three-way, all three must return the *same* size as each other.

Printing the sizes and trusting a human to read them is not a guard. The
three-way's own size check was print-only until this happened; its numbers
survive because the sizes were in fact identical in every run, but that was
luck rather than design.

## 2026-08-22 — a resident Magento worker, and what it is worth

The number this project was started for, produced by an application rather than
by the server.

mcube (qoliber, private) is a resident-worker architecture for Magento built
against FrankenPHP. It runs on phrust unmodified through
`docs/fixtures/mcube/phrust-worker.php`, which supplies the two things it asks of
a server — a `frankenphp_handle_request()` to drive its loop, and a worker-mode
marker to check at boot. Nothing in the application is patched.

Magento 2.4.9, production mode, **full page cache on**, four workers each,
`oha -c 8`, six rounds with the order rotated. All three returned the identical
111,553-byte homepage, and the worker reported `x-mcube-unreset: 0` — no live
shared instance still holding the previous request's state — before any speed
number was taken.

| | req/s (median) | range |
|---|---|---|
| **phrust, mcube resident worker** | **957.5** | 859–1187 |
| nginx + php-fpm | 129.2 | 123–131 |
| phrust `request-cycle` | 115.1 | 102–123 |

**7.4× nginx + php-fpm**, on the workload and the cache configuration a real
store runs.

### Why the gap is this large, and why the cache does not close it

Full page cache saves the *rendering*. It does not save the *bootstrap*: a
per-request model builds Magento's object manager, reads its configuration and
assembles its plugin graph before it can discover that the page was cached. That
is why nginx + php-fpm and `request-cycle` sit together at ~120 req/s while the
resident worker, which pays neither, is at ~950.

[What worker mode would be worth on Magento](#2026-08-19--what-worker-mode-would-be-worth-on-magento)
predicted ~10× from first principles in August and could not demonstrate it,
because neither phrust nor FrankenPHP had a recipe. The prediction was close and
the reason it went unclaimed for so long was that the missing piece was never
the server.

### What this measurement is not

- **Not a like-for-like ini comparison.** Unlike `bench/magento.sh`, this harness
  does not pin one php.ini across the three servers; php-fpm runs on the
  container defaults. The `request-cycle`-against-fpm difference here (115 vs
  129) is therefore not evidence of anything about phrust, and should not be read
  against the tie those two measured under a shared ini. The headline gap is an
  order of magnitude and no ini difference accounts for it.
- **One warm URL.** A real traffic mix includes cache misses, cart and checkout,
  where the bootstrap saving remains but the rendering cost returns. Expect a
  smaller ratio in aggregate.
- **The spread is wide.** The worker ranged 859–1187 across six rounds, the usual
  behaviour of this machine under sustained load. The median is the figure; the
  peak is not.
- **`unreset: 0` was checked on a request, not soaked.** It is the right property
  and the right instrument, but a handful of requests is not a soak.

### What phrust had to change

Two things, both small, and one of them was a bug this exercise found:

1. `$_SERVER['PHRUST_WORKER']` now exists, because
   `function_exists('phrust_handle_request')` is true in every mode and a
   resident application needs something to refuse on.
2. It is set for the worker's **boot**, not only per request. The first
   implementation set it per request; a resident application checks it before
   entering its loop, so it saw nothing, refused, and returned — and the child
   then exited and was respawned forever while every request hung with nothing
   logged at any level.

## 2026-08-22 — the same resident application on both servers

Every earlier phrust-against-FrankenPHP number on this page used a synthetic
worker or a framework demo. This one runs **mcube on both**: the same resident
Magento architecture, the same `mcube/worker.php`, four workers each. On phrust
it goes through `docs/fixtures/mcube/phrust-worker.php`, which supplies a
`frankenphp_handle_request()` delegating to `phrust_handle_request()` so that
nothing in the application is patched — and which costs phrust one extra PHP
function call per request, left in rather than optimised away.

Both returned the identical 111,553-byte homepage with `x-mcube-unreset: 0`,
checked before any speed number was taken.

| | req/s (median) | range |
|---|---|---|
| FrankenPHP worker | 1132.5 | 1006–1188 |
| phrust worker (master relay) | 1120.9 | 925–1176 |

**A tie — 1% apart, with the ranges overlapping and the lead changing hands
three times in six rounds.**

### Why this does not contradict the Symfony result

FrankenPHP is 1.37× ahead of phrust's *direct* mode on Symfony `/whoami`, and
about 2.5× ahead of the master relay. This measurement uses the **relay**, which
is the slower of phrust's two paths, and it still ties.

The two results agree once you notice what each workload is made of. `/whoami`
returns a few bytes and spends almost all its time in the server, so a fixed
per-request overhead is most of the measurement. A Magento page at ~1100 req/s
spends its time inside PHP, and the same overhead is a rounding error. Stated
generally, and this is the useful form:

> phrust's deficit against FrankenPHP is a roughly fixed per-request cost. It
> decides the benchmark when the server is the bottleneck and disappears when
> the application is.

Which means the honest claim is workload-dependent, not directional. phrust is
behind on server-overhead-dominated workloads and level on PHP-dominated ones —
and Magento, the workload this project exists for, is the second kind.

### What it does not say

- **One warm URL, six rounds, wide spread** (phrust 925–1176). A tie is what the
  data supports; a 1% difference in either direction is not.
- **The relay, not direct mode.** Direct mode cannot be used here because the
  static/media fallbacks need the master in the request path — see the design
  spec's §10. So this is phrust's slower path, and closing that tension would
  only help.
- **Nothing about isolation.** Both reported `unreset: 0`. The difference that
  remains between them is not throughput: a crashing worker takes down one
  phrust child and one request, where FrankenPHP's workers are threads in one
  process.

## 2026-08-22 — what pre-booting the zygote is worth

Worker mode boots the application once *per child*: four workers hold four
independent copies of the container, and a child recycled for isolation pays the
whole bootstrap again. Measured here, a Magento boot is **1.1–1.2 s**. A threaded
server has no choice about this, because it cannot `fork()`.

`pool.preboot` has the zygote run the worker script itself and fork the pool at
the point PHP first asks for a request — after the application is built, before
any request state exists. Every child resumes inside that call with the
application shared copy-on-write, and a recycle becomes a `fork()` rather than a
boot.

### Memory: a real but modest saving

Σ PSS, which attributes a shared page once. mcube on Magento 2.4.9, FrankenPHP's
`num_threads` matched to its worker count so its fixed pool does not distort the
per-worker figure.

| workers | FrankenPHP | phrust | phrust + preboot |
|---|---|---|---|
| 1 | 140 MB | 65 MB | 70 MB |
| 2 | 155 MB | 77 MB | 78 MB |
| 4 | 184 MB | 102 MB | **92 MB** |
| 8 | 241 MB | 151 MB | **130 MB** |

Marginal cost per added worker: **14.4 MB** FrankenPHP, **12.3 MB** phrust,
**8.6 MB** with preboot — about a 30% cut, not the near-zero that forking a warm
heap suggests. PHP refcounts every object header it touches, so a worker dirties
shared pages simply by reading the container. This is v1 spec §15's "copy-on-write
sharing eroded by PHP writing to shared pages (refcounts)", and it is the ceiling
on this technique.

Note preboot is *worse* at one worker (70 against 65): the zygote holds a copy
that nothing shares. It breaks even around two workers and pays from four up.

### Recycling: the result that matters

mcube recycles a worker every `MCUBE_MAX_REQUESTS` requests as a security
control — it bounds how many customers one undetected isolation failure can
reach. Tightening it is therefore a safety decision, and on any server that
cannot fork it is paid for in bootstraps.

Four workers, `oha -c 8`, three rounds each:

| | recycle every 1000 | recycle every 50 | throughput retained |
|---|---|---|---|
| phrust, plain | 1001 req/s | 317 req/s | 32% |
| phrust, **preboot** | 1199 req/s | **735 req/s** | **61%** |

At twenty times the isolation, pre-booting is **2.3× faster**, and the two
ranges do not overlap (plain 270–355, preboot 652–903).

That is the argument for a forking server stated as a number: **asking for more
isolation costs about half as much.** It does not become free — a fork into a
~130 MB heap is not nothing, and the child still re-runs whatever its worker
script does above the loop — but the difference between keeping 32% and keeping
61% of throughput is the difference between a security control you can afford and
one you cannot.

### Caveats

- **Off by default, and not yet safe to recommend.** Pre-booting subjects a
  worker script to the boot script's rule: it must not open a network
  connection, because every child would then share that socket and their
  protocol streams would interleave. phrust's fd-hygiene check currently wraps
  only the boot script. Extending it to the pre-booted worker script is required
  before this is a default.
- One machine, three rounds, one warm URL. The recycling gap is large and the
  ranges are disjoint; the memory figures are single runs per point.
- The "no recycling" ceiling arm aborted on a port that had not been released,
  so the upper bound is not measured here.

## In-process workers on PHP 8.5.9

On 12 December 2026, we compared Phrust before and after the shared
queue and PHP request changes with FrankenPHP 1.12.7. Both Phrust
executables linked to the same ZTS library. All three builds reported PHP
8.5.9 ZTS. Phrust loaded 36 extensions and FrankenPHP loaded 78. OPcache
was enabled with 256 MiB and timestamp checks off. JIT was off.

All three used the same worker script per application, four PHP workers,
production caches and 64 persistent HTTP/1.1 connections. FrankenPHP had
five configured PHP threads. On an Intel Core Ultra 7 265K we pinned the
servers to CPUs 0–7 and oha 1.14.0 to CPUs 8–19. We warmed each server,
then loaded one server at a time in rotating order over loopback without
compression. The table shows median requests per second from five
15-second rounds.

| Route | Phrust before | Phrust updated | FrankenPHP |
|---|---:|---:|---:|
| Symfony 7.4.26 `/whoami` | 32,145 | 36,854 | 35,763 |
| Laravel 13.46.0 `/up` | 22,142 | 24,911 | 24,356 |

All 13,173,375 timed requests returned HTTP 200. We checked normalized
response samples and worker boot IDs before and after each series. Phrust's
median p99 latency dropped from 2.73 to 2.26 ms on Symfony and from 3.89
to 3.34 ms on Laravel. Both endpoints are lightweight. The small differences
between servers should be checked on the actual deployment workload.

### Confirmation after the resource fixes

After correcting request input cleanup and persistent connection teardown,
we repeated the comparison with the final build and FrankenPHP. The same
routes, PHP version, workers and connections ran for three 10-second
rounds per server. All 3,738,185 timed responses returned HTTP 200.

| Route | Phrust req/s | FrankenPHP req/s | Phrust p99 | FrankenPHP p99 |
|---|---:|---:|---:|---:|
| Symfony | 37,806 | 36,277 | 2.13 ms | 2.42 ms |
| Laravel | 25,652 | 24,937 | 3.01 ms | 3.27 ms |

This confirmation used two resident servers. The five-round series used
three. Compare within each series. The two sets of measurements do not
isolate the performance effect of resource cleanup.

## 2026-12-13 worker session cleanup and shared storage

These measurements distinguish the cost of the new lifecycle on an ordinary
framework route from the cost of actually using a store. They describe this
host and these fixtures. The store is opt-in. The [operator guide](shared-store.md)
covers its scope, session locking and limits.

### Framework routes with the store disabled

Same machine, PHP 8.5.9 ZTS, four PHP workers, 64 persistent HTTP/1.1 connections.
The server used CPUs 0–7 and the client used CPUs 8–19 on loopback. Server
order rotated each round. Each value is the median of five 10-second runs after
warm-up. Each run checked response sizes, status codes and client errors.
Before and after the run, the harness checked normalized bodies and worker
identities. Separate runtime probes confirmed four warmed threads, OPcache
on and JIT off. FrankenPHP 1.12.7 loaded 78 extensions and Phrust loaded 36,
so matching PHP versions still leaves differences between the builds.

| Route | Before req/s | After req/s | FrankenPHP req/s | After vs before | After vs FrankenPHP |
|---|---:|---:|---:|---:|---:|
| Symfony 7.4 `/whoami` | 37,104 | 37,004 | 35,707 | −0.27% | +3.63% |
| Laravel 13 `/up` | 25,191 | 25,307 | 24,460 | +0.46% | +3.46% |

| Route | Before p95 | After p95 | FrankenPHP p95 | Before PSS | After PSS |
|---|---:|---:|---:|---:|---:|
| Symfony | 1.964 ms | 1.966 ms | 2.119 ms | 66.36 MiB | 66.29 MiB |
| Laravel | 2.860 ms | 2.819 ms | 2.970 ms | 55.44 MiB | 55.41 MiB |

All 9,250,438 measured responses succeeded. Before and after throughput ranges
overlapped for each application. The small differences are within run-to-run
variation. Neither route starts a session or calls the cache. PSS is a snapshot
of proportional resident memory during the test. Longer soak testing is
needed to characterize growth.

### Shared data workloads

`bench/store_bench.py` measures HTTP requests including routing and PHP.
Each session request picks one of 1,000 synthetic IDs, opens the session,
increments a counter and explicitly closes it. Garbage collection by PHP
and strict ID validation are disabled in this synthetic fixture. Each cache
request fetches one warmed 1 KiB string and checks its length and last byte.
Redis 7.4.11 runs on loopback with persistent worker connections through
phpredis 6.3.0. APCu is 5.1.28. LMDB uses its synchronous defaults.

Each column uses four PHP workers, 64 persistent connections and the same CPU
sets as the framework run. The two groups were measured separately on the
same Intel Core Ultra 7 265K. Values are medians of three five-second samples
with rotating order after warm-up. The second group sets
`TOKIO_WORKER_THREADS=4` for Phrust and checks a sample of session values
outside the timed runs. The first uses the normal one-thread HTTP runtime
for four PHP workers. FrankenPHP runs unchanged in each group.

| HTTP workload | Default req/s | Default p95 | Four HTTP threads req/s | Four HTTP threads p95 |
|---|---:|---:|---:|---:|
| Phrust file sessions | 91,739 | 0.860 ms | 251,508 | 0.314 ms |
| Phrust memory sessions | 93,297 | 0.863 ms | 248,898 | 0.343 ms |
| Phrust LMDB sessions | 3,740 | 18.330 ms | 3,718 | 18.741 ms |
| FrankenPHP file sessions | 210,382 | 0.661 ms | 208,678 | 0.661 ms |
| Phrust memory hit | 103,101 | 0.783 ms | 278,002 | 0.340 ms |
| Phrust LMDB hit | 102,726 | 0.787 ms | 278,050 | 0.337 ms |
| Phrust APCu hit | 103,467 | 0.786 ms | 278,425 | 0.338 ms |
| Phrust Redis hit | 103,760 | 0.752 ms | 188,175 | 0.464 ms |

All 38,012,070 measured requests returned HTTP 200 and the expected payload
length. On these short handlers the default HTTP runtime limits throughput.
Four HTTP threads make Phrust file and memory sessions competitive with
FrankenPHP files. This is a configuration effect. Files and memory have
similar throughput here. A warm LMDB read also performs well, while a
synchronous LMDB commit on each session update is much slower. PHP file
writes, in-memory writes and LMDB commits have different persistence costs.

For very small handlers, try the following on a host with spare CPU and
compare with the default on your own workload.

```bash
TOKIO_WORKER_THREADS=4 phrust serve --config /etc/phrust.toml
```

These comparisons use the initial store build. Two later changes added the
atomic cache touch operation and a startup check for an unconfigured session
store. Neither operation runs on these measured routes.

### Confirmation on the final binary

A separate run compared both HTTP thread counts on the final build and
repeated the pre-change and FrankenPHP controls. We kept four PHP workers
and 64 connections, with three six-second samples per route and configuration.

| Route | Before req/s | Final default req/s | Final with four HTTP threads req/s | FrankenPHP req/s |
|---|---:|---:|---:|---:|
| Symfony | 36,705 | 37,370 | 37,592 | 36,288 |
| Laravel | 25,439 | 24,763 | 25,459 | 24,487 |

These 4,468,767 requests also passed the HTTP checks. On Laravel the shorter
default run was 2.7% below the control. Its individual samples ranged from
24,285 to 25,726 req/s. Four HTTP threads recovered that difference on
this host. The server keeps its existing default to avoid assuming that
all deployments have spare cores. Recheck both throughput and tail latency
before selecting the thread count.

A separate PHP 8.5.13 ZTS regression kept one worker alive for 4,200 requests.
It updated the same 8 KiB session and rewrote a single cache key each time.
At requests 200 and 4,200, PHP reported 456,096 bytes in use and one open
resource. The process showed 6,752 KiB anonymous PSS at both checkpoints.
This checks repeated replacement of a fixed working set. It does not cover
growing key sets, arbitrary application state or long-term production traffic.

## 2026-12-13 production hardening

For this comparison both binaries used PHP 8.5.13 ZTS on the same host.
The control was built from the working tree immediately before the hardening
changes. Each workload used four PHP workers, 64 persistent connections,
server CPUs 0–7 and client CPUs 8–19. The values are medians of three
five-second samples per build after warmup. The storage harness used four
HTTP threads and the container's local disk for LMDB. The two builds ran
in separate passes with workload order rotated within each pass.

| Storage workload | Before req/s | After req/s | Before p95 | After p95 |
|---|---:|---:|---:|---:|
| LMDB session update | 3,826 | 7,147 | 17.598 ms | 10.387 ms |
| Memory session update | 247,279 | 246,056 | 0.355 ms | 0.357 ms |
| PHP file session update | 155,403 | 164,181 | 0.537 ms | 0.495 ms |
| Memory cache hit | 273,874 | 275,079 | 0.342 ms | 0.340 ms |
| LMDB cache hit | 274,500 | 275,165 | 0.339 ms | 0.342 ms |

The two storage passes checked HTTP status and response length for
28,802,341 measured requests. Grouping pending LMDB writes raised median
throughput by 86.8% with synchronous commits. The gain depends on storage
latency and concurrent writers sharing the same process. Individual
workers in separate processes still commit independently. Repeat the
[performance gate](shared-store.md#stability-and-performance-checks) on
the target volume before choosing a backend.

A separate three-minute mixed test completed 2,885,311 requests with
eight clients, four PHP threads, a recycle every 5,000 requests and
2,883,678 cache evictions. The atomic counter and per-session sequences
matched. Anonymous PSS measured 12,372 KiB after 18 seconds and 12,636 KiB
at the end. See the [rapid recycling test](internals/memory.md#why-thread-attachment-matters)
for a separate check of repeated worker restarts. A multi-hour run on a
representative application remains part of deployment validation.

For the store-disabled check we used the default HTTP runtime and
alternated the two Phrust binaries within each round. Both used PHP
8.5.13 ZTS with OPcache enabled and JIT disabled. Normalized response
bodies matched and all four workers stayed booted on each route.

| Route | Before req/s | After req/s | Change |
|---|---:|---:|---:|
| Symfony `/whoami` | 35,791 | 35,663 | −0.36% |
| Laravel `/up` | 25,290 | 24,874 | −1.64% |

Both medians were slightly lower. These short runs establish the size of
the observed difference. Repeat longer runs on the target hardware to
decide whether the difference is persistent.

## 2026-12-13 RC1 worker performance

Phrust 1.0.0-rc1 ran with four in-process PHP threads. FrankenPHP 1.12.7
ran with four PHP workers. The tests used PHP 8.5.9 ZTS on both servers
to match the PHP version bundled with this FrankenPHP build. The Phrust
installer ships a separate PHP 8.5.13 ZTS build.

| Route | Server | Req/s | p95 ms | PSS MiB | Cycles/req | CPU µs/req |
|---|---|---:|---:|---:|---:|---:|
| Symfony 7.4 `/whoami` | Phrust | 37,663 | 1.909 | 69.8 | 607,885 | 118.0 |
| Symfony 7.4 `/whoami` | FrankenPHP | 36,172 | 2.100 | 154.9 | 696,506 | 135.6 |
| Laravel 13 `/up` | Phrust | 25,458 | 2.786 | 59.1 | 873,667 | 169.3 |
| Laravel 13 `/up` | FrankenPHP | 24,699 | 2.970 | 143.9 | 975,650 | 189.7 |

Each column shows the median of five 10-second runs after warmup. We
alternated the order of the servers within each round. The servers ran on
CPUs 0–7 of an Intel Core Ultra 7 265K. The load generator ran on CPUs 8–19
using 64 persistent connections over HTTP/1.1 loopback. OPcache was enabled
with 256 MiB, timestamp validation off and JIT disabled. There were
6,180,750 successful responses across the 20 measured runs, with no client
errors. We checked normalized response bodies and worker boot IDs before
and after load. Both routes skip sessions and the shared store.

For each run, attach Linux perf to the server process, including its
threads. Start the counter before starting the client and stop it as soon
as the client exits. On this hybrid Intel CPU the event was
`perf stat -e cpu_core/cycles/ -p "$server_pid"`. The recorded counter ran
100% of the time in each sample. Divide total cycles by successful responses.
CPU time uses the change in process user and system ticks from
`/proc/PID/stat`, converted to microseconds and divided by responses. Both
measurements exclude the client. Memory uses `Pss` from
`/proc/PID/smaps_rollup` immediately after each run. PSS apportions shared
pages between processes. Peak memory and long-term growth need separate tests.

Phrust served 4.1% more requests per second on Symfony and 3.1% more on
Laravel. It used 12.7% and 10.5% fewer cycles per request, respectively.
These comparisons reflect the tested builds. Phrust loaded 36 PHP
extensions and FrankenPHP loaded 78. They also differed in
`auto_globals_jit` and `implicit_flush`. The trials do not isolate the cost
of the language or runtime. Sample variation matters for small differences.

Inspect [all runs as JSON](https://phrust.dev/benchmarks.json) or
[download the CSV](https://phrust.dev/benchmarks.csv). Both include total
cycles, request counts and the per-run values used for the medians.
