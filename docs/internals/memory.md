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

### Against the kill criterion

Spec §14.2 says that below 40% sharing, "the memory argument is false; stop and
rethink". Measured 86.8%, with every child having served requests. The criterion
is met with a wide margin, and `crates/phrust/tests/memory.rs` fails the build
if it ever regresses below 40%.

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

`crates/phrust/tests/memory.rs` now fails the build if a reused child grows by
more than a kilobyte per request. Note the default `requests_per_child = 1` was
never affected — that measurement was flat before the fix and after it.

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
