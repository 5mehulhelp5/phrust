<?php
/**
 * Magento's front controller, instrumented.
 *
 * The question this answers: inside a server where opcache is already warm,
 * how much of a Magento request is bootstrap — the part phrust's warm boot
 * would eliminate — and how much is the request itself?
 *
 * Timings go to a file rather than headers, because Magento sends its own
 * response and would drop them.
 */

use Magento\Framework\App\Bootstrap;

$t0 = microtime(true);
require __DIR__ . '/../app/bootstrap.php';
$t1 = microtime(true);

$bootstrap = Bootstrap::create(BP, $_SERVER);
$app = $bootstrap->createApplication(\Magento\Framework\App\Http::class);
$t2 = microtime(true);

register_shutdown_function(static function () use ($t0, $t1, $t2): void {
    $t3 = microtime(true);
    file_put_contents(
        '/tmp/magento-timing.log',
        sprintf(
            "autoload=%.2f objectmanager=%.2f handle=%.2f total=%.2f\n",
            ($t1 - $t0) * 1000,
            ($t2 - $t1) * 1000,
            ($t3 - $t2) * 1000,
            ($t3 - $t0) * 1000,
        ),
        FILE_APPEND,
    );
});

$bootstrap->run($app);
