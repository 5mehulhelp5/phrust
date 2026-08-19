<?php
/**
 * phrust front controller for Symfony.
 *
 * The kernel was booted once in the zygote and inherited by this child through
 * fork(), so there is nothing to bootstrap here — only a request to handle.
 *
 * With the default `requests_per_child = 1` this file runs exactly once per
 * child, and the child exits afterwards. Whatever the request did to the
 * kernel dies with it, so a warm kernel costs nothing in isolation.
 */

use Symfony\Component\HttpFoundation\Request;

$kernel = $GLOBALS['phrust_kernel'] ?? null;

if ($kernel === null) {
    http_response_code(500);
    header('Content-Type: text/plain');
    echo "phrust: the kernel was not booted. Start with --boot phrust-boot.php\n";
    return;
}

// Restore the environment the boot script loaded; see phrust-boot.php.
foreach ($GLOBALS['phrust_env'] ?? [] as $name => $value) {
    $_ENV[$name] ??= $value;
    $_SERVER[$name] ??= $value;
}

$request = Request::createFromGlobals();
$response = $kernel->handle($request);
$response->send();
$kernel->terminate($request, $response);
