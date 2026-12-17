<?php
declare(strict_types=1);

// Rebuild the same application and clients once per PHP request.
require dirname(__DIR__).'/app.php';
require __DIR__.'/clients.php';
require __DIR__.'/KernelApp.php';

$clients = new Clients(1);
try {
    $app = new KernelApp($clients, getenv('RC2_FRAMEWORK'), requestCycle: true);
    $input = new Input(
        $_SERVER['REQUEST_METHOD'],
        parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH),
        $_SERVER['QUERY_STRING'] ?? '',
        [['X-Probe', $_SERVER['HTTP_X_PROBE'] ?? '']],
        file_get_contents('php://input'),
        $_SERVER['REMOTE_ADDR'] ?? '',
    );
    [$code, $json] = $app->handle($input);
    http_response_code($code);
    header('Content-Type: application/json');
    echo $json;
} finally {
    $clients->close();
}
