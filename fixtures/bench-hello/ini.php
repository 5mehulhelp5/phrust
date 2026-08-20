<?php
foreach ([
    'opcache.enable', 'opcache.jit', 'opcache.jit_buffer_size',
    'opcache.validate_timestamps', 'opcache.memory_consumption',
    'auto_globals_jit', 'opcache.enable_cli',
] as $k) {
    printf("%-30s %s\n", $k, var_export(ini_get($k), true));
}
printf("%-30s %s\n", 'php_version', PHP_VERSION);
printf("%-30s %s\n", 'zend_thread_safe', var_export(ZEND_THREAD_SAFE, true));
printf("%-30s %s\n", 'opcache_jit_active', var_export(function_exists('opcache_get_status')
    ? (opcache_get_status(false)['jit']['enabled'] ?? null) : null, true));
