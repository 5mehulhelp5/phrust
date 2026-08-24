# The failure model

What happens when each part of phrust dies, and why. Every row below has a test
in `crates/phrust/tests/resilience.rs`.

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
| PHP fatal error, `request-cycle` or `fork-per-request` | That request returns **500**, carrying PHP's own error message | The child serves the response, then exits; the zygote replaces it. |
| PHP fatal error, `worker` | The same **500** | The child **keeps serving**. See the caveat below — this is the one row where the model is weaker than the others. |
| Child reaches `requests_per_child` | None — response is served normally | `child_exiting` is set on the final frame so the master does not reuse the connection. |
| Zygote dies | In-flight requests on its children fail | The master restarts it, and first kills its process group so the orphaned children do not linger. |
| Master dies | All requests fail | The zygote and every child die with it. Nothing is left running. |
| Boot script fails | Nothing is served | The server exits non-zero. It never serves traffic from a half-booted zygote. |

## Why a PHP fatal is 500, not 502

A fatal error is the *application* failing, which is what a 500 means. A 502
would say phrust failed to reach a working backend, which is untrue and sends
the operator looking in the wrong place.

The shim contains the bailout, so the process survives and PHP's error message
is already in the output buffer — the client gets the real error rather than a
generic gateway page. But the engine's state after a bailout is not
trustworthy, so the child serves that one response and then exits. The cost is
one refork, roughly a millisecond.

### Except in worker mode, where it does not exit

A resident worker holds the booted application, so retiring it costs a full
bootstrap rather than a fork — on Magento, over a second — and the shim's
`zend_catch` therefore returns into the worker's loop instead. That is a
deliberate trade and it is weaker than the rule above, in a way worth stating
plainly: `zend_bailout()` longjmps out of the handler's VM frames without
unwinding them, and nothing repairs `EG`'s execute state afterwards. A worker
that has taken a fatal is serving from an interpreter this document elsewhere
calls untrustworthy, and it keeps doing so.

Two things bound it in practice. The bailout is contained by a `zend_try`
around the handler call, so the abandoned frames belong to that request rather
than to the loop. And `requests_per_child` retires the worker on a schedule,
which is another reason not to leave it at `0` on an application that can
fatal.

It is not a full answer, and the honest version is that worker mode trades this
for the thing worker mode is for. An application whose fatals are routine
should run `request-cycle`.

Note for anyone reading the shim: that handler uses `zend_try`, not the
`zend_first_try` every entry point called from Rust uses. It is a PHP function,
so the VM already holds a bailout address, and `zend_first_try` would null it —
destroying `php_execute_script`'s address on the first request and turning a
later bailout into `exit(-1)` inside a forked child.

If PHP set its own error status (a deliberate `503`, say), that is left alone;
only a success status is overridden.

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
- **No circuit breaker.** A boot script that fails permanently makes the
  supervisor retry every second, forever, logging each attempt.
- **In-flight requests are lost, not retried**, when their child dies. Retrying
  is not obviously safe — the request may not be idempotent — so it is
  deliberately not attempted.
