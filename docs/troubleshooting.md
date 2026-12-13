# Troubleshooting

## "the boot script left sockets open"

```
zygote failed: the boot script left sockets open, which every forked child would share:
  fd 5: socket:[68104878] - TCP connection to 127.0.0.1:3306
Open connections after forking, not during the boot script: children sharing one
socket interleave their writes and corrupt the protocol.
```

**What happened.** Your boot script opened a network connection — a database, a
cache, a message queue. The zygote forks children *after* running that script,
and a forked child inherits every open descriptor. So all of your children are
holding the same connection, not one each.

**Why it is refused rather than warned about.** Several processes writing into
one connection interleave their bytes mid-message. The server sees a corrupt
protocol, the client sees responses meant for someone else, and the symptom
appears as a database or cache bug. It would be intermittent, load-dependent,
and very hard to trace back here. Refusing to start is far kinder.

**How to fix it.** Move connection opening out of the boot script and let it
happen lazily, on first use, inside a request. Every framework worth using
already does this — the usual cause is a boot script that eagerly warms a
connection, or a bootstrap that reads configuration *from* the database.

```php
// Not this, in the boot script:
$GLOBALS['db'] = new PDO($dsn, $user, $pass);

// This: the connection opens inside a request, in the child that will use it.
$GLOBALS['db'] = fn () => new PDO($dsn, $user, $pass);
```

If bootstrap genuinely needs the database — reading a config table, say — read
it, then close the connection before the script ends.

**Files are fine.** The check reports sockets only. An open log file is not a
shared protocol stream, and children appending to one behave sensibly.

## Every request returns 502

The child serving each request is dying. Check the server log: a child that
segfaults is reported by the zygote as it forks a replacement.

If the log is quiet, confirm the zygote is alive at all. The master restarts a
dead zygote, but a zygote that dies during *boot* — a broken boot script — makes
the master exit rather than retry.

## Requests return 500

Check the server log for PHP errors. The response body is generic by default.
An uncaught fatal or an oversized response retires the child. If you see 502
while a dependency is slow, check `server.request_timeout` and the child exit
log before retrying. The request may already have changed application state.

## Sessions behave oddly with `requests_per_child = 0`

Sessions themselves are handled — phrust closes them between requests. But other
per-request module state is not reset when a child is reused: `setlocale`,
`date_default_timezone_set`, static properties, and any extension holding state
in module globals.

Set `requests_per_child = 1` (the default) if you see state crossing between
requests. See [the warm request mechanism](internals/warm-request-mechanism.md)
for the full list of what does and does not reset.

## Memory grows over time

With `requests_per_child = 0` a child never reclaims request memory, because
PHP's request shutdown would free the arena the booted application lives in.
That is what `requests_per_child` bounds — lower it.

See [memory](internals/memory.md) for why copy-on-write sharing also erodes the
longer a child runs.
