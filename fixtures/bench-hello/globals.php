<?php
// Does each request see its own superglobals, or the previous request's?
$handler = static function (): void {
    printf("q=%s uri=%s cookie=%s\n",
        $_GET['q'] ?? 'MISSING',
        $_SERVER['REQUEST_URI'] ?? 'MISSING',
        $_COOKIE['c'] ?? 'MISSING');
};
$loop = function_exists('phrust_handle_request') ? 'phrust_handle_request' : 'frankenphp_handle_request';
while ($loop($handler)) {
}
