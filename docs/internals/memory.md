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
[benchmarks](../benchmarks.md).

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

### What is still leaking

Fixing that uncovered a second leak underneath it, which is **not fixed**.

The measurement above used plain requests, which exercise only `$_SERVER`. A
request carrying parameters leaks about 3.5 kB more, and it scales with the data:

| request shape (reused child) | leaked per request |
|---|---|
| plain | **0 B** — fixed |
| 10 headers, 400 B each | **0 B** — fixed |
| 30 query parameters | 3,504 B |
| 30 POST fields | 4,669 B |
| 20 cookies | 2,781 B |
| file upload | 440 B |

What is known about it:

- It is inside **PHP's own heap** — `memory_get_usage()` sees it, so it is not
  a phrust allocation.
- It is **not the superglobal arrays**. Releasing `PG(http_globals)` fixes the
  `$_SERVER` half only; additionally deleting `$_GET`, `$_POST`, `$_COOKIE` and
  `$_REQUEST` from the global symbol table changes nothing, and instrumentation
  confirms the arrays are then held by no one.
- It is **not `$_REQUEST`**: `request_order=` leaves it unchanged.
- It **is** tied to building them: `variables_order=S` gives 0 B per request.
- **opcache accounts for about 960 B of it**; without opcache 2.5 kB remains.
  The garbage collector is irrelevant.
- It is **not the per-request interned string table**. Recycling it with
  `zend_interned_strings_deactivate()` / `activate()` between requests runs
  without crashing and changes the figure by nothing.

Root cause not yet found. `a_reused_child_leaks_when_a_request_carries_parameters`
pins the size so a regression is visible, and phrust warns at startup whenever
children are reused.

**The default `requests_per_child = 1` has no leak at all**, measured across
query strings, POST bodies, cookies, headers and uploads —
`the_default_pool_does_not_grow_for_any_request_shape` fails the build if that
ever changes. It is another reason the default is the default.

### Measuring this correctly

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

This is another argument for the default `requests_per_child=1`: sharing is
highest immediately after a fork.

## Reproducing

```bash
docker compose run --rm dev cargo test -p phrust --test memory -- --test-threads=1 --nocapture
```
