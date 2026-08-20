<?php

/**
 * Laravel under phrust worker mode.
 *
 * Everything above the loop runs once; everything inside runs per request. That
 * is the whole difference from public/index.php.
 *
 * STATUS: untested against a real installation. The container resets below are
 * the ones Laravel Octane performs for the same reason, but Octane also patches
 * framework internals that this script cannot. Verify your own application's
 * behaviour — particularly anything holding the request, the authenticated user,
 * or a database connection in a singleton — before trusting it.
 */

use Illuminate\Contracts\Http\Kernel;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Facade;

define('LARAVEL_START', microtime(true));

require __DIR__.'/../vendor/autoload.php';

/** @var \Illuminate\Foundation\Application $app */
$app = require_once __DIR__.'/../bootstrap/app.php';
$kernel = $app->make(Kernel::class);

$bootId = bin2hex(random_bytes(6));
$served = 0;

while (phrust_handle_request(static function () use ($app, $kernel, $bootId, &$served): void {
    $request = Request::capture();

    // The container caches the *first* request it resolved, along with anything
    // built from it. Left alone, request two is served the request-one instance
    // — which is how one user ends up holding another's session.
    $app->forgetInstance('request');
    Facade::clearResolvedInstance('request');
    $app->instance('request', $request);

    $response = $kernel->handle($request);

    $response->headers->set('X-Phrust-Boot', $bootId);
    $response->headers->set('X-Phrust-Requests', (string) ++$served);

    $response->send();
    $kernel->terminate($request, $response);
})) {
}
