<?php
/**
 * Runs an mcube resident worker under phrust, with no changes to mcube.
 *
 * mcube (github.com/qoliber, private) is a resident-worker architecture for
 * Magento built against FrankenPHP. Its Magento-side work — an ObjectManager
 * that feeds Magento's own `Resetter` every object the factory builds, and an
 * audit that counts how many shared instances would survive a request holding
 * the last customer's state — is server-agnostic. The coupling to FrankenPHP is
 * two things:
 *
 *   1. `while (frankenphp_handle_request($handler))` as the loop.
 *   2. A boot guard on `$_SERVER['FRANKENPHP_WORKER'] === '1'`, because
 *      `function_exists()` cannot answer the question: FrankenPHP registers
 *      that function in classic mode too and only throws when it is called.
 *
 * phrust has the same shape, so this shim supplies both and then hands over.
 * Nothing in mcube is patched, which is the point: if the adaptation needs a
 * fork of the application, it is not an adaptation.
 *
 * Run it with:
 *
 *   phrust serve --mode worker \
 *     --handler  /path/to/this/phrust-worker.php \
 *     --worker   /path/to/this/phrust-worker.php \
 *     --docroot  /path/to/mcube/pub \
 *     --children 1
 *
 * `--children 1` deliberately, for the reason mcube's Caddyfile gives for
 * `num 1`: with several resident workers, sequential requests land on arbitrary
 * ones and a cross-request state leak hides behind a coin flip. One worker makes
 * every state bug reproducible.
 */

declare(strict_types=1);

// Refuse early and loudly rather than serve one customer another's session.
if (($_SERVER['PHRUST_WORKER'] ?? null) !== '1') {
    http_response_code(500);
    header('Content-Type: text/plain');
    echo "This worker must run under phrust worker mode "
        . "(--mode worker --worker <this file>)\n";
    return;
}

$root = getenv('MCUBE_ROOT') ?: '/mcube';
$worker = $root . '/mcube/worker.php';

if (!is_file($worker)) {
    http_response_code(500);
    header('Content-Type: text/plain');
    echo "mcube worker not found at $worker; set MCUBE_ROOT\n";
    return;
}

// mcube's boot guard. It is checking for worker mode, which we have already
// established; the variable name is FrankenPHP's only because that is the
// server it was written against.
$_SERVER['FRANKENPHP_WORKER'] = '1';

// The loop. phrust does not define frankenphp_handle_request(), so mcube's
// `while (frankenphp_handle_request($handler))` binds to this and drives
// phrust's loop instead. Same contract: block for a request, run the handler,
// send what it wrote, return true — or false when the child should retire.
if (!function_exists('frankenphp_handle_request')) {
    /**
     * @param callable():void $handler
     */
    function frankenphp_handle_request(callable $handler): bool
    {
        return phrust_handle_request($handler);
    }
}

require $worker;
