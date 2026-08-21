<?php
// A worker for a child that owns its own socket. Reports which booted process
// answered, so a test can tell one kernel per child from one per request.
$bootId = bin2hex(random_bytes(6));
$served = 0;

$handler = static function () use ($bootId, &$served): void {
    header('Content-Type: text/plain');
    printf("boot=%s served=%d pid=%d uri=%s remote=%s len=%d\n", $bootId, ++$served, getmypid(),
        $_SERVER['REQUEST_URI'] ?? '?',
        $_SERVER['REMOTE_ADDR'] ?? '-',
        strlen(file_get_contents('php://input')));
};

$loop = function_exists('phrust_handle_request') ? 'phrust_handle_request' : 'frankenphp_handle_request';
while ($loop($handler)) {
}
