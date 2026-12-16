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
use Illuminate\Support\Facades\Facade;

define('LARAVEL_START', microtime(true));

require __DIR__.'/../vendor/autoload.php';

/** @var \Illuminate\Foundation\Application $app */
$app = require_once __DIR__.'/../bootstrap/app.php';
$kernel = $app->make(Kernel::class);

$bootId = bin2hex(random_bytes(6));
$served = 0;

// One closure, built once: rebuilding it per request would allocate
// needlessly and reset any static state inside it.
$handler = static function (?Phrust\Request $input = null) use ($app, $kernel, $bootId, &$served): void {
    // RC2 native workers build only the server fields HttpFoundation needs.
    // Keep PHP's own input parsing and the framework's request factory.
    if ($input !== null) {
        $_SERVER = $input->serverParams() + $_SERVER;
    }
    $request = Request::capture();

    try {
        $response = $kernel->handle($request);
        $response->headers->set('X-Phrust-Boot', $bootId);
        $response->headers->set('X-Phrust-Requests', (string) ++$served);
        $response->send();
        $kernel->terminate($request, $response);
    } finally {
        // Laravel merges a loaded session into the driver's existing attributes.
        // Release cached stores after the middleware has saved this response.
        // The session manager itself is also held by StartSession middleware.
        if ($app->resolved('session')) {
            $app->make('session')->forgetDrivers();
            $app->forgetInstance('session.store');
            Facade::clearResolvedInstance('session.store');
        }
        if ($app->resolved('auth')) {
            $app->make('auth')->forgetGuards();
            $app->forgetInstance('auth.driver');
            Facade::clearResolvedInstance('auth.driver');
        }
        $app->forgetScopedInstances();
    }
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
