<?php
/**
 * SPIKE — Magento in worker mode. Not a recipe; an experiment with a pass/fail.
 *
 * The question: can a worker script make Magento serve different URLs
 * correctly, without patching Magento? docs/worker-mode.md says no, because the
 * request is a shared instance in the object manager built from the first
 * request's $_SERVER, and `_resetState()` on the request and response changes
 * the bytes but not the routing.
 *
 * What this tries instead of resetting individual objects: roll the whole
 * container back. Snapshot `_sharedInstances` after boot — at which point it
 * holds bootstrap objects and nothing request-shaped — and restore that
 * snapshot before every request. Anything a request created is dropped, so the
 * request object is rebuilt from the current $_SERVER rather than reused.
 *
 * This is the same shape as Magento's own
 * TestFramework\ApplicationStateComparator\ObjectManager, which keeps a
 * hand-written `bootstrappedObjects` whitelist and discards the rest. Taking a
 * snapshot gets the whitelist for free.
 *
 * Pass condition, from crates/phrust/tests/magento.rs: different URLs must
 * return different pages, and a missing page must 404.
 *
 * RESULT, 2026-08-21 — correct, and leaks.
 *
 *   Correctness PASSES. Twelve rounds over four URLs against request-cycle,
 *   comparing title, status and byte size: every URL matched, no size drift.
 *   Throughput about 1.5x request-cycle.
 *
 *   Memory FAILS. About 2 MB retained per request. Ten rounds at ~200 req/s
 *   took the worker tree from 11.1 GB to 32.8 GB, where request-cycle measured
 *   the same way stays between 48 and 366 MB. Restoring _sharedInstances drops
 *   our reference to what the request built; it does not make it garbage,
 *   because objects retained from boot still point into it. That is what
 *   Magento's Resetter and its WeakMap exist to solve, and why the test
 *   framework decorates the FACTORY to track instances rather than swapping
 *   the shared array.
 *
 * DO NOT POINT THIS AT A PRODUCTION STORE. It is kept so the next attempt —
 * decorating the production FactoryInterface to register every instance with a
 * Resetter, then calling _resetState() between requests — starts from a known
 * position rather than from scratch.
 *
 * To run it: copy into the store's pub/ directory (it resolves
 * ../app/bootstrap.php relative to itself) and point phrust at it with
 * `--worker pub/phrust-worker-spike.php --mode worker`.
 */

use Magento\Framework\App\Bootstrap;
use Magento\Framework\App\Http;
use Magento\Framework\App\ObjectManager;
use Magento\Framework\App\State;

require __DIR__ . '/../app/bootstrap.php';

$_SERVER['SCRIPT_NAME'] = '/index.php';
$_SERVER['SCRIPT_FILENAME'] = __DIR__ . '/index.php';

$bootstrap = Bootstrap::create(BP, $_SERVER);

// Force the object manager into existence now, so the snapshot below is taken
// against a booted container rather than an empty one.
$objectManager = ObjectManager::getInstance();

$sharedInstances = new ReflectionProperty(
    \Magento\Framework\ObjectManager\ObjectManager::class,
    '_sharedInstances'
);
$snapshot = $sharedInstances->getValue($objectManager);

// Bootstrap captured $_SERVER at construction. Each request gets a fresh one,
// so the copy it holds has to be updated or every request is routed as the
// boot-time one.
$bootstrapServer = new ReflectionProperty(Bootstrap::class, 'server');

// State::setAreaCode() throws on a second call and nothing clears it — State is
// not one of the 202 classes implementing ResetAfterRequestInterface.
$areaCode = new ReflectionProperty(State::class, '_areaCode');

$bootId = bin2hex(random_bytes(6));
$served = 0;

$handler = static function () use (
    $bootstrap,
    $objectManager,
    $sharedInstances,
    $snapshot,
    $bootstrapServer,
    $areaCode,
    $bootId,
    &$served
): void {
    // Roll the container back. Everything the previous request built is
    // dropped; everything boot built survives.
    $sharedInstances->setValue($objectManager, $snapshot);
    $bootstrapServer->setValue($bootstrap, $_SERVER);
    $areaCode->setValue($objectManager->get(State::class), null);

    header('X-Phrust-Boot: ' . $bootId);
    header('X-Phrust-Requests: ' . ++$served);

    $application = $bootstrap->createApplication(Http::class);
    $response = $application->launch();
    $response->sendResponse();
};

$loop = function_exists('phrust_handle_request')
    ? 'phrust_handle_request'
    : 'frankenphp_handle_request';

while ($loop($handler)) {
}
