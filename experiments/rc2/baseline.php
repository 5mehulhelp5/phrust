<?php
declare(strict_types=1);
require __DIR__.'/app.php';

if (getenv('RC2_DRIVER') === 'amp') {
    require __DIR__.'/async/clients.php';
    $app = new Clients(1);
} else {
    $app = new App();
}
$handler = $app;
require __DIR__.'/native.php';
if ($app instanceof Clients) {
    $app->close();
}
