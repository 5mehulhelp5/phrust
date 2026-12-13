# The failure model

This page covers process-isolated pools. The experimental
[in-process worker pool](../worker-mode.md#in-process-workers) shares a
single process and has different crash and timeout behavior.

The process and HTTP regression checks live in `crates/phrust/tests/resilience.rs`,
`crates/phrust/tests/worker_mode.rs` and `tests/production.py`.

## The process tree

```
master (tokio, multithreaded)
  └── zygote (single-threaded, own process group, dies with the master)
        ├── child ─┐
        ├── child  ├─ each dies with the zygote
        └── child ─┘
```

Two invariants hold the tree together:

- **The zygote leads its own process group**, so the whole worker tree can be
  removed in one `kill(-pgid)`.
- **Every process carries `PR_SET_PDEATHSIG`**, so nothing outlives its parent.

Both exist for the same reason: an orphaned worker is never harmless. It can no
longer receive a request — the surviving zygote binds a fresh socket — but it
still holds a full copy of the warm heap. Leaking one leaks an application's
worth of memory.

`PR_SET_PDEATHSIG` is cleared by `fork()`, so a forked child re-establishes it
immediately, and checks `getppid()` afterwards in case the parent died in the
window before the call — otherwise the signal would never arrive.

## What happens when things die

| Failure | Effect on the request | Effect on everything else |
|---|---|---|
| Child segfaults or is killed mid-request | That request returns **502** | None. Other in-flight requests complete normally; the zygote forks a replacement. |
| Uncaught PHP fatal in any mode | **500** with a generic body, preserving an explicit 4xx or 5xx status | The child retires after sending the response. |
| Child exceeds `request_timeout` | Usually **502** via the master, a closed connection in direct mode | The kernel kills the child and the zygote replaces it. |
| Child reaches `requests_per_child` | None — response is served normally | The zygote replaces the child without crash backoff. |
| Zygote dies | In-flight requests on its children fail | The master restarts it, and first kills its process group so the orphaned children do not linger. |
| Master dies | All requests fail | The zygote and every child die with it. Nothing is left running. |
| Boot script fails | Nothing is served | The server exits non-zero. It never serves traffic from a half-booted zygote. |

## PHP errors and worker retirement

The shim catches fatal errors inside C and marks the buffered response as
failed. phrust discards partial output and headers, logs diagnostics on the
server by default, and retires the child. An ordinary `exit()` ends just the
current request. A worker can continue after handling its own exceptions.

Worker callbacks and output finalization use `zend_try` to preserve the
enclosing script's bailout target. On a fatal error the shim first returns
through the Rust response callback and then leaves the VM. The zygote
distinguishes scheduled retirement from workers that die during startup.

## Admission and cancellation

The master gives a request ten seconds to reserve capacity and reach a child.
A queued request can be cancelled. Once dispatched, an independent task keeps
the permit until the exchange completes, the connection fails, or the IPC
deadline expires. The server never retries automatically. A disconnected
client may have initiated a write that still commits.

## Why the master supervises rather than restarts in-process

The zygote must stay single-threaded to `fork()` safely, and the master is
aggressively multithreaded. They can never be the same process, so the master
supervises the zygote exactly as any process manager would: spawn, poll,
restart, with a backoff on repeated failures.

The supervisor polls with `try_wait()` rather than blocking in `wait()`, so a
shutdown never has to interrupt a blocked call.

## What is not covered yet

- **No memory ceiling per child.** `setrlimit` is planned; today a runaway
  script can grow until the kernel intervenes.
- **Readiness measures process availability.** A child reports when it
  reaches its first accept loop. Health of application dependencies requires
  a separate check. A required pool with no live children for 120 seconds
  causes the supervisor to stop the service.
- **In-flight requests are lost, not retried**, when their child dies. Retrying
  is not obviously safe — the request may not be idempotent — so it is
  deliberately not attempted.
