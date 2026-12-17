<?php
declare(strict_types=1);

require dirname(__DIR__).'/app.php';
require __DIR__.'/clients.php';
require __DIR__.'/AmpScheduler.php';

$concurrent = function_exists('phrust_amphp_concurrency');
$slots = $concurrent ? phrust_amphp_concurrency() : 1;
$app = new Clients($slots);
try {
    $handler = $app;
    $framework = getenv('RC2_FRAMEWORK');
    if ($framework && str_ends_with($framework, '-kernel')) {
        require __DIR__.'/KernelApp.php';
        $handler = new KernelApp($app, $framework);
    } elseif ($framework) {
        require __DIR__.'/FrameworkProbe.php';
        $handler = new FrameworkProbe($app, $framework);
    }
    if ($concurrent) {
        (new AmpScheduler($slots, $handler->handle(...)))->run();
    } else {
        require dirname(__DIR__).'/native.php';
    }
} finally {
    $app->close();
}
