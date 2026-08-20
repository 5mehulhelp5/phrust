<?php

/**
 * Laravel under phrust worker mode.
 *
 * Everything above the loop runs once; everything inside runs per request. That
 * is the whole difference from public/index.php.
 *
 * STATUS: covered by laravel_worker.rs, which runs a real Laravel install this
 * way and checks that two users' sessions stay separate across interleaved
 * requests. Those tests were themselves verified by injecting a cross-request
 * leak and confirming they fail.
 *
 * What they do not cover is your application. Anything holding the request, the
 * authenticated user, or a database handle in a singleton of your own is state
 * that now outlives the request — check it.
 */

use Illuminate\Contracts\Http\Kernel;
use Illuminate\Http\Request;

define('LARAVEL_START', microtime(true));

require __DIR__.'/../vendor/autoload.php';

/** @var \Illuminate\Foundation\Application $app */
$app = require_once __DIR__.'/../bootstrap/app.php';
$kernel = $app->make(Kernel::class);

$bootId = bin2hex(random_bytes(6));
$served = 0;

// One closure, built once: rebuilding it per request would allocate
// needlessly and reset any static state inside it.
$handler = static function () use ($kernel, $bootId, &$served): void {
    $request = Request::capture();

    // Note what is NOT here. Laravel's own kernel rebinds the request and
    // clears the resolved facade on every handle() — Foundation/Http/Kernel.php
    // does `$this->app->instance('request', $request)` and
    // `Facade::clearResolvedInstance('request')` itself. An earlier version of
    // this script repeated both; removing them changed nothing, verified by
    // injecting a real cross-request leak and watching the tests catch it.

    $response = $kernel->handle($request);

    $response->headers->set('X-Phrust-Boot', $bootId);
    $response->headers->set('X-Phrust-Requests', (string) ++$served);

    $response->send();
    $kernel->terminate($request, $response);
};

// The loop function differs by server, the handler does not. FrankenPHP's
// frankenphp_handle_request() has the same shape as phrust's, so this one script
// runs unmodified on either — which is what makes bench/four-way.sh a comparison
// of servers rather than of worker scripts. Delete the fallback if you do not
// want it; nothing else depends on it.
$loop = function_exists('phrust_handle_request')
    ? 'phrust_handle_request'
    : 'frankenphp_handle_request';

while ($loop($handler)) {
}
