# Benchmarks

> Numbers here are committed as measured, including the unflattering ones.
> See [the design](superpowers/specs/2026-08-19-phrust-design.md) §4 for why
> that matters: phrust's case rests on application compatibility, not on
> winning microbenchmarks.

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
