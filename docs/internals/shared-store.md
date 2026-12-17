# Store implementation

Start with the [operator guide](../shared-store.md) for configuration, PHP
usage and capacity planning. This page follows a value through the code.

## Startup and process ownership

`crates/phrust/src/config.rs` validates the optional `phrust_store::Config`
after CLI overrides. `crates/phrust/src/main.rs` installs the in-process store
before worker threads start. Without a configured store, the runtime's
`OnceLock` stays empty. No store thread, timer, database directory or data
table is created.

For process pools, the master first opens and drops the LMDB environments to
check the path and permissions. It forwards the same serialized configuration
to the main, fallback and route zygotes. A zygote records its PID and defers
opening the environments until a different PID first asks for data. This
prevents an open environment or an active transaction from crossing a fork.
Each process opens one environment per table. A mutex serializes first use,
and only a successful open populates the shared cell. A failed operation
returns the error and allows the next call to retry. Once initialized, reads
skip this mutex. In-process worker recycling leaves the process-wide store alive.

## Crossing the language boundary

`crates/phrust-sys/src/shim.c` registers the PHP functions and the native
`ps_module` implemented in `store.h`. PHP retains ownership of its input
strings. Each call passes a pointer and a length, preserving embedded zero
bytes. PHP allocators and callbacks are confined to C, so an engine bailout
cannot jump across a live Rust store operation.

`crates/phrust-sys/src/store.rs` borrows the inputs only for that call. Reads
put the returned `Arc<[u8]>` in a thread-local slot. C copies the bytes into a
Zend string and immediately releases the slot. There are no pointers into
an LMDB transaction or a PHP heap in shared storage. On an allocation bailout,
request finalization also clears any outstanding read result.

Cache operations go directly to the cache table. Native PHP sessions and
framework sessions use different lease slots. A framework key starts with
`framework:` and PHP's native ID alphabet excludes the colon. This prevents
collisions even when the IDs are textually identical. A write failure from
the native handler sets a thread-local failure flag. PHP itself can return
success from a flush after emitting a warning, so Phrust checks this flag
during completion of both warm and conventional requests.

## Concurrency

`crates/phrust-store/src/lib.rs` exposes byte tables, expiry and counters.
Each change computes the replacement and its return value inside one
critical section. A counter parses a signed 64-bit decimal, checks addition
for overflow, and retains the old expiry. A failed operation does not
replace the previous value. Touch changes only the deadline in that same
critical section. The cache and session tables have independent budgets.

For `add`, PHP serializes the value before crossing into Rust. A live key
aborts the mutation and returns false. An expired key counts as a miss.
Serialization and application callbacks never run while a Rust lock or
LMDB transaction is held.

- `memory.rs` pairs a hash map with an ordered set of deadlines. Both share
  reference-counted keys. Replacing a key removes its previous deadline, so
  one hot key cannot build an unbounded history of expiry records.
- `disk.rs` uses LMDB named databases `data-v1` and `expiry-v1` inside each
  table's environment. A value starts with an eight-byte big-endian expiry
  in Unix milliseconds. The expiry index key is the same timestamp followed
  by the data key. Indefinite values have no index entry. A single write
  transaction changes both databases. Readers finish their snapshots before
  returning to PHP. LMDB serializes writers per environment.
  Concurrent sets on the same table in one process enqueue owned bytes.
  One caller drains the pending writes into a synchronous transaction.
  Callers arriving during that commit form the next batch. Each caller
  receives its own result after commit, keeping session leases until the
  write completes. When the file size plus incoming bytes reaches the last
  128 KiB of the map, writes that reclaim no expired entries test for 64 KiB
  of working space. The allocation uses a 481-byte key outside the public
  range. The transaction removes it before commit, so no reader sees the
  probe. Cleanup can use this space. A full map aborts the transaction. Phrust tries to
  commit expired-row cleanup separately, halving the cleanup limit until
  a batch fits or even a single removal fails. If it reclaimed rows, it
  retries the mutation once against a fresh snapshot. If the batch still
  exceeds capacity, Phrust tries its members individually. Other errors fail
  the batch. Add, counters, touch and deletes retain independent write
  transactions. The on-disk format and sync flags stay unchanged.
- `locks.rs` extends exclusion for a single session beyond a single operation.
  The memory implementation waits on a condition variable. The LMDB
  implementation maps the ID to a stable file using FNV-1a modulo 4,096
  and retries a busy kernel lock at one-millisecond intervals. The lease
  owns the file descriptor. Closing it releases the lock, including on
  process exit. The configured timeout applies to acquiring that lease.
  It does not impose a time limit on disk I/O or a database commit.

PHP can change IDs during regeneration. The bridge drops the old lease before
acquiring a different one. `session_abort()` ends the native lease without
a write. Laravel can omit a call to `close()`, so its bridge releases on
write, destroy, explicit close and request finalization. An application
should finish one framework session before opening another on the same thread.

## Regression checks

| Test | Contract |
|---|---|
| `crates/phrust-store/tests/store.rs` | Both backends, capacity, binary strings, TTL, locks and counter contention |
| `tests/store_soak.py` | Eight independent sessions, cache pressure, exact counters, recycling, anonymous PSS and descriptor counts |
| `tests/store.py` | Warm PHP lifecycle, handler registration, expiry, failure cleanup, memory plateau, simultaneous requests and process restart |
| `tests/session_parity.py` | Identical single-worker lifecycle assertions under FrankenPHP and Phrust |
| `tests/store_adapters.py` | Typed cache, Symfony session and PSR-6 bridge, Laravel cache repository and session store |
| `tests/production.py` | Session and counter persistence across full PHP shutdown and process replacement |
| `bench/store_bench.py` | HTTP throughput and latency for session writes and cache hits |

The store is local to one host and assumes trusted application code.
There is no network listener, replication, distributed lock protocol or
automatic migration. Profile contention and persistence costs with your
actual concurrency, key distribution and payloads before rollout.
