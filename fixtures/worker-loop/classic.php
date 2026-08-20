<?php
/**
 * The same application, written the way php-fpm requires: bootstrap and one
 * request, every time. Identical work to worker.php — the only difference is
 * how often the bootstrap runs.
 */
$booted = microtime(true);
usleep(250_000);
$bootId = bin2hex(random_bytes(6));
$catalog = [];
for ($i = 0; $i < 20_000; $i++) {
    $catalog[$i] = ['sku' => sprintf('SKU-%08d', $i), 'price' => $i * 1.5];
}

$item = $catalog[977];
header('Content-Type: text/plain; charset=utf-8');
printf(
    "boot_id=%s pid=%d served=1 uptime=%.1fs sku=%s query=%s\n",
    $bootId, getmypid(), microtime(true) - $booted, $item['sku'], $_GET['q'] ?? '-'
);
