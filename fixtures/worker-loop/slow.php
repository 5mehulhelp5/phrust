<?php
/**
 * A worker whose requests take long enough to still be in flight when the
 * server is asked to stop.
 */
$bootId = bin2hex(random_bytes(4));

while (phrust_handle_request(static function () use ($bootId): void {
    $ms = (int) ($_GET['ms'] ?? 0);
    if ($ms > 0) {
        usleep($ms * 1000);
    }
    header('Content-Type: text/plain; charset=utf-8');
    printf("done=%d pid=%d boot=%s\n", $ms, getmypid(), $bootId);
})) {
}
