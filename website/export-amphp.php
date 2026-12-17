<?php
declare(strict_types=1);

// Keep the site's standalone deployment independent of the source tree.
// Check both literal examples before producing the mdBook chapter.
require_once __DIR__.'/src/site.php';
$guide = guides()['/docs/amphp'];
$root = dirname(__DIR__).'/experiments/rc2/async/';
foreach (['configure'=>'quote.toml', 'worker'=>'quote.php'] as $section=>$file) {
    $example = $guide['sections'][$section][2][1];
    if (rtrim(file_get_contents($root.$file)) !== $example) {
        throw new RuntimeException("Update the AMPHP guide to match $file");
    }
}
$guide['links'] = [
    'rc2-modes.md'=>'Compare throughput by mode',
    'worker-mode.md'=>'Regular PHP workers',
    'configuration.md#amphp-and-amphp_concurrency-rc2-experiment'=>'Driver settings',
    'rc2-multi.md'=>'Performance and resource usage',
    'rc2-kernels.md'=>'Symfony and Laravel lifecycle',
];
echo markdown($guide);
