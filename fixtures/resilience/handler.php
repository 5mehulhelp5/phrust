<?php
// Dispatcher for the resilience tests: one handler, several behaviours.
$uri = $_SERVER['REQUEST_URI'] ?? '/';

if (str_starts_with($uri, '/fatal')) {
    definitely_not_a_function();
}

if (str_starts_with($uri, '/slow')) {
    usleep(400000); // 400ms, long enough to be killed mid-request
}

echo 'pid=' . getmypid() . ' ok';
