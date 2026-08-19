<?php
/**
 * The demo application's bootstrap.
 *
 * Runs exactly once, in the zygote, before any child is forked. It does what a
 * framework bootstrap does: takes real time, and leaves a large object graph
 * behind that every request reads from.
 *
 * Functions and classes are declared HERE, not in the handler. The handler file
 * is executed again for every request a child serves, and PHP's function table
 * persists across those executions, so a top-level `function` or `class` in the
 * handler fatals with "Cannot redeclare" on the second request. See
 * docs/internals/warm-request-mechanism.md.
 */

$started = microtime(true);

final class Product
{
    public function __construct(
        public readonly int $id,
        public readonly string $sku,
        public readonly string $name,
        public readonly float $price,
        public readonly array $attributes,
    ) {
    }
}

/** Requests served since boot, across every child. */
function demo_total_requests(): int
{
    $file = sys_get_temp_dir() . '/phrust-demo-counter';
    $handle = fopen($file, 'c+');
    if ($handle === false) {
        return 0;
    }
    flock($handle, LOCK_EX);
    $count = (int) stream_get_contents($handle) + 1;
    ftruncate($handle, 0);
    rewind($handle);
    fwrite($handle, (string) $count);
    flock($handle, LOCK_UN);
    fclose($handle);
    return $count;
}

/**
 * Memory of the whole worker tree, read live from /proc.
 *
 * RSS counts a shared page against every process holding it; PSS divides it by
 * the number of processes sharing it. The gap is the copy-on-write saving.
 */
function demo_worker_memory(): array
{
    $rss = $pss = 0;
    $workers = [];
    foreach (glob('/proc/[0-9]*') ?: [] as $dir) {
        $cmdline = @file_get_contents("$dir/cmdline");
        if ($cmdline === false) {
            continue;
        }
        $argv = explode("\0", $cmdline);
        if (count($argv) < 2 || !str_ends_with($argv[0], 'phrust') || $argv[1] !== 'zygote') {
            continue;
        }
        $rollup = @file_get_contents("$dir/smaps_rollup");
        if ($rollup === false
            || !preg_match('/^Rss:\s+(\d+)/m', $rollup, $r)
            || !preg_match('/^Pss:\s+(\d+)/m', $rollup, $p)) {
            continue;
        }
        $rss += (int) $r[1];
        $pss += (int) $p[1];
        $workers[] = ['pid' => (int) basename($dir), 'rss' => (int) $r[1], 'pss' => (int) $p[1]];
    }
    usort($workers, fn ($a, $b) => $a['pid'] <=> $b['pid']);
    return [
        'workers' => $workers,
        'rss_mb'  => round($rss / 1024, 1),
        'pss_mb'  => round($pss / 1024, 1),
        'sharing' => $rss > 0 ? round((1 - $pss / $rss) * 100, 1) : 0.0,
    ];
}

/** Renders an associative array as a key/value table. */
function demo_bag(array $values): string
{
    if ($values === []) {
        return '<span class="empty">empty</span>';
    }
    $rows = '';
    foreach ($values as $key => $value) {
        $shown = is_scalar($value) ? (string) $value : json_encode($value);
        $rows .= '<tr><th>' . htmlspecialchars((string) $key, ENT_QUOTES) . '</th><td>'
            . htmlspecialchars((string) $shown, ENT_QUOTES) . '</td></tr>';
    }
    return "<table class=\"kv\">$rows</table>";
}

$catalog = [];
for ($i = 1; $i <= 40000; $i++) {
    $catalog[$i] = new Product(
        $i,
        sprintf('SKU-%08d', $i),
        "Demo product $i with a reasonably descriptive product name",
        round(5 + ($i % 500) / 3, 2),
        ['colour' => ['blue', 'red', 'green'][$i % 3], 'size' => $i % 40, 'tags' => ['new', 'sale']],
    );
}

$services = [];
for ($i = 0; $i < 15000; $i++) {
    $services["service.number.$i"] = [
        'class' => "Vendor\\Module\\Service$i",
        'arguments' => ['config' => str_repeat('x', 48), 'shared' => true],
    ];
}

// Deliberate extra cost, so the browser can see what is NOT paid per request.
usleep(250000);

$GLOBALS['demo'] = [
    'boot_id'    => bin2hex(random_bytes(6)),
    'booted_at'  => date('H:i:s'),
    'boot_ms'    => round((microtime(true) - $started) * 1000, 1),
    'catalog'    => $catalog,
    'services'   => $services,
    'zygote_pid' => getmypid(),
];
