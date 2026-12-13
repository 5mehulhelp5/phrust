# The fork model

This is the default process model. [In-process workers](../worker-mode.md#in-process-workers)
use PHP threads and bypass the zygote.

## The problem

PHP throws away your application on every request. `php-fpm` keeps *processes*
alive, and opcache keeps *compiled bytecode* alive, but neither keeps the
**booted application** alive: the autoloader's class map, the DI container, the
parsed configuration, the compiled routes. Magento pays 100–300ms rebuilding
that on every single request.

## The mechanism

```
zygote process                          child processes
──────────────                          ───────────────
php_module_startup()      once
php_request_startup()     once
  execute boot.php        once   ─┐
  (request left OPEN)              │  fork()   ┌─ child: execute handler.php
                                   ├──────────►├─ child: execute handler.php
warm heap: container,              │           └─ child: execute handler.php
config, autoloader, routes  ───────┘
                                          each child inherits the warm heap
                                          copy-on-write — no re-boot, no copy
```

The zygote starts a PHP request, runs the boot script inside it, and then
**deliberately does not shut that request down**. `Request::leak()` is the API
that says so. A forked child therefore wakes up inside a live request with the
application fully booted, and only has to execute the handler.

## Why the zygote must be single-threaded

`fork()` copies only the calling thread. Every other thread simply ceases to
exist in the child — but their memory does not. If another thread held a mutex
at the moment of the fork, that mutex is locked forever in the child, and the
first child that touches it deadlocks.

PHP's allocator, and glibc's, both take locks. So:

- the master starts each zygote by executing a fresh copy of the binary;
- nothing in the zygote's dependency graph may start a thread;
- the master, which is aggressively multithreaded, never forks.

This constraint is why phrust can do something FrankenPHP cannot: Go's runtime
is unavoidably multithreaded, so a Go program cannot safely fork a warm heap.

## Why children `_exit` rather than `exit`

`exit()` runs atexit handlers and destructors. In a child, those would tear down
state that belongs to the zygote — PHP's module shutdown in particular. The
child's job is to stop existing, cleanly and immediately, which is what
`_exit()` does.

## Reforking

The zygote's main loop is a blocking `wait()`. When any child exits — because it
reached `requests_per_child`, crashed, or was killed — `wait()` returns and the
zygote forks a replacement. There is no polling and no timer.

This is also the crash-resilience story: a segfault in one child is one failed
request, not a failed server.

## Connection distribution

The zygote binds the worker socket **after** booting and **before** forking, so:

- the socket appearing on disk tells the master that the zygote has bound it;
- every child inherits the same listening descriptor and calls `accept()` on it;
- the kernel distributes connections across children with no user-space
  scheduler, no fd passing, and no coordination.

Each serving child connects to a separate readiness socket after boot and
any preboot fork. It holds that connection through busy and idle periods.
The kernel closes it on exit. The status endpoint requires a live connection
in every active pool and returns 503 during drain.

## The file descriptor hazard

Children inherit the zygote's open descriptors. If a boot script opens a MySQL
or Redis connection, **every child shares that socket** and they will corrupt
each other's protocol streams.

The rule is: a boot script must not open network connections. The zygote
snapshots `/proc/self/fd` either side of the boot script and **refuses to
start** if a socket appeared, naming the descriptor and, where the kernel will
say, what it is connected to:

```
the boot script left sockets open, which every forked child would share:
  fd 5: socket:[68104878] - TCP connection to 127.0.0.1:3306
```

Failing at startup is far kinder than the alternative, which is intermittent
protocol corruption that looks like a database bug. See
[troubleshooting](../troubleshooting.md).
