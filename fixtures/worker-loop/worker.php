<?php
/**
 * A phrust worker script: the application boots once, then serves.
 *
 * Everything above the loop runs a single time for the life of the process.
 * `phrust_handle_request()` blocks until a request arrives, installs its
 * superglobals, calls the closure, sends whatever it wrote, and returns true —
 * or false when this child should retire.
 *
 * Nothing here is rebuilt between requests. That is the entire point.
 */

$booted = microtime(true);
usleep(250_000);                       // stand-in for a framework bootstrap
$bootId = bin2hex(random_bytes(6));    // proves the boot happened once
$catalog = [];
for ($i = 0; $i < 20_000; $i++) {
    $catalog[$i] = ['sku' => sprintf('SKU-%08d', $i), 'price' => $i * 1.5];
}

$served = 0;

while (phrust_handle_request(static function () use ($bootId, $catalog, $booted, &$served): void {
    $served++;

    // Read from state built at boot, as a real application would.
    $item = $catalog[($served * 977) % count($catalog)];

    header('Content-Type: text/plain; charset=utf-8');
    printf(
        "boot_id=%s pid=%d served=%d uptime=%.1fs sku=%s query=%s\n",
        $bootId,
        getmypid(),
        $served,
        microtime(true) - $booted,
        $item['sku'],
        $_GET['q'] ?? '-',
    );
})) {
    // The loop body is empty on purpose: the handler did the work.
}
