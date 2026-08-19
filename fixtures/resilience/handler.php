<?php
// Dispatcher for the resilience tests: one handler, several behaviours.
$uri = $_SERVER['REQUEST_URI'] ?? '/';

if (str_starts_with($uri, '/fatal')) {
    definitely_not_a_function();
}

if (str_starts_with($uri, '/redirect-then-exit')) {
    // Exactly what Symfony's Runtime does at the end of every request: send a
    // response, then exit(). A clean exit is not a fatal error.
    http_response_code(302);
    header('Location: /somewhere');
    echo 'redirecting';
    exit;
}

if (str_starts_with($uri, '/exit-ok')) {
    echo 'pid=' . getmypid() . ' exited-cleanly';
    exit(0);
}

if (str_starts_with($uri, '/slow')) {
    usleep(400000); // 400ms, long enough to be killed mid-request
}

echo 'pid=' . getmypid() . ' ok';
