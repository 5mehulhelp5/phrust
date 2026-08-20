<?php
// As little PHP as possible, so what is left is almost entirely the server's
// own per-request cost. The gap here is the plumbing gap.
$handler = static function (): void {
    echo "ok\n";
};
$loop = function_exists('phrust_handle_request')
    ? 'phrust_handle_request'
    : 'frankenphp_handle_request';
while ($loop($handler)) {
}
