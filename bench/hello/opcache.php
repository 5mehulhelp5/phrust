<?php
// Is opcache actually active under phrust's own SAPI?
$s = function_exists('opcache_get_status') ? @opcache_get_status(false) : null;
printf(
    "sapi=%s opcache_loaded=%s enabled=%s cached_scripts=%s hits=%s misses=%s memory_used=%.1fMB\n",
    php_sapi_name(),
    extension_loaded('Zend OPcache') ? 'yes' : 'NO',
    $s ? ($s['opcache_enabled'] ? 'yes' : 'NO') : 'n/a',
    $s['opcache_statistics']['num_cached_scripts'] ?? '-',
    $s['opcache_statistics']['hits'] ?? '-',
    $s['opcache_statistics']['misses'] ?? '-',
    ($s['memory_usage']['used_memory'] ?? 0) / 1048576,
);
