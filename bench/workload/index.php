<?php
/**
 * A request whose weight is controllable, so the server's share of the cost can
 * be measured as the application's work grows.
 *
 *   ?q=N     N database queries
 *   ?f=N     N file reads and writes (a file cache, roughly)
 *   ?c=N     N thousand iterations of string and array work (templating)
 *   ?cache=1 serve from a file cache when warm, as a full-page cache would
 *
 * Everything is deliberately ordinary PHP: the point is to be representative,
 * not fast.
 */

$queries = max(0, min(500, (int) ($_GET['q'] ?? 0)));
$files   = max(0, min(500, (int) ($_GET['f'] ?? 0)));
$cpu     = max(0, min(500, (int) ($_GET['c'] ?? 0)));
$useCache = ($_GET['cache'] ?? '0') === '1';

$cacheDir = sys_get_temp_dir() . '/phrust-workload';
@mkdir($cacheDir, 0777, true);
$cacheKey = $cacheDir . '/page-' . md5("$queries|$files|$cpu") . '.html';

if ($useCache && is_readable($cacheKey) && filemtime($cacheKey) > time() - 60) {
    header('X-Cache: HIT');
    echo file_get_contents($cacheKey);
    return;
}

$out = [];

// Database: a fresh connection plus N queries, which is what a page without a
// persistent connection actually does.
if ($queries > 0) {
    $pdo = new PDO('mysql:host=db;dbname=magento', 'magento', 'magento', [
        PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
    ]);
    for ($i = 0; $i < $queries; $i++) {
        $row = $pdo->query('SELECT ' . $i . ' AS n, NOW() AS t')->fetch(PDO::FETCH_ASSOC);
        $out[] = $row['n'];
    }
}

// Filesystem: the read-modify-write pattern of a file cache.
for ($i = 0; $i < $files; $i++) {
    $path = $cacheDir . '/frag-' . ($i % 50) . '.txt';
    if (is_readable($path)) {
        $out[] = strlen(file_get_contents($path));
    }
    file_put_contents($path, str_repeat("fragment $i ", 40));
}

// CPU: string and array churn, which is what templating and hydration are.
for ($i = 0; $i < $cpu * 1000; $i++) {
    $out[] = strlen(sprintf('SKU-%08d-%s', $i, md5((string) $i)));
}

$body = sprintf(
    "pid=%d queries=%d files=%d cpu=%dk sum=%d mem=%dKB\n",
    getmypid(), $queries, $files, $cpu, array_sum($out), memory_get_usage() / 1024
);

if ($useCache) {
    file_put_contents($cacheKey, $body);
    header('X-Cache: MISS');
}
echo $body;
