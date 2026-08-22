<?php
/**
 * A worker script that opens a socket above its loop.
 *
 * Harmless without pre-booting: each child opens its own. With `preboot` the
 * zygote opens it once and every child inherits that one descriptor, so several
 * processes write into the same connection and interleave their bytes —
 * corruption that presents as a database bug rather than a server bug.
 *
 * A listening socket rather than a connection, so the fixture needs nothing
 * external to be running; `/proc/self/fd` cannot tell the difference and
 * neither can a forked child.
 */
$leaked = stream_socket_server('tcp://127.0.0.1:0');

while (phrust_handle_request(static function () use ($leaked): void {
    header('Content-Type: text/plain; charset=utf-8');
    printf("leaked=%s\n", $leaked === false ? 'no' : 'yes');
})) {
}
