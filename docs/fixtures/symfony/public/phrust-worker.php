<?php

/**
 * Symfony under phrust worker mode.
 *
 * Everything above the loop runs once, for the life of the process. Everything
 * inside it runs per request. That split is the entire difference from
 * public/index.php, which rebuilds the kernel every time.
 *
 * Copy this into your application's public/ directory and point phrust at it:
 *
 *     [php]
 *     docroot = "/srv/app/public"
 *     worker  = "/srv/app/public/phrust-worker.php"
 *
 *     [pool]
 *     mode = "worker"
 */

use App\Kernel;
use Symfony\Component\Dotenv\Dotenv;
use Symfony\Component\HttpFoundation\Request;

// Deliberately NOT autoload_runtime.php. That file *runs* the application, which
// is what index.php wants and a worker does not: the worker owns the loop.
require_once dirname(__DIR__).'/vendor/autoload.php';

(new Dotenv())->bootEnv(dirname(__DIR__).'/.env');

// phrust rebuilds the superglobals for every request, which means anything
// Dotenv wrote into $_ENV/$_SERVER is gone by the second one. Applications that
// resolve %env(...)% lazily would see it disappear mid-life, so keep a copy and
// put it back before the request is built.
$environment = $_ENV;

$kernel = new Kernel($_SERVER['APP_ENV'] ?? 'dev', (bool) ($_SERVER['APP_DEBUG'] ?? false));
$kernel->boot();

// Symfony resets stateful services between requests only under Messenger; for
// HTTP it relies on the process dying. It no longer does, so the worker has to
// ask. Without this, anything tagged kernel.reset — the profiler, the token
// storage, the validator's context — carries into the next request.
$resetter = $kernel->getContainer()->get('services_resetter');

$bootId = bin2hex(random_bytes(6));
$served = 0;

// One closure, built once: rebuilding it per request would allocate
// needlessly and reset any static state inside it.
$handler = static function (?Phrust\Request $input = null) use ($kernel, $resetter, $environment, $bootId, &$served): void {
    // RC2 native workers build only the server fields HttpFoundation needs.
    // Keep PHP's own input parsing and the framework's request factory.
    if ($input !== null) {
        $_SERVER = $input->serverParams() + $_SERVER;
    }
    foreach ($environment as $name => $value) {
        $_ENV[$name] = $value;
        $_SERVER[$name] ??= $value;
    }

    $request = Request::createFromGlobals();
    $response = $kernel->handle($request);

    // How phrust's tests tell a booted kernel from a rebuilt one. Harmless in
    // production, but there is no reason to keep it there.
    $response->headers->set('X-Phrust-Boot', $bootId);
    $response->headers->set('X-Phrust-Requests', (string) ++$served);

    $response->send();

    // terminate() runs the kernel.terminate listeners; reset() returns the
    // container to the state the next request expects. Both are needed, and in
    // this order.
    $kernel->terminate($request, $response);
    $resetter->reset();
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
