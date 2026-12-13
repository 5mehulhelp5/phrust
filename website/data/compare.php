<?php
// Keep the results in sync with the charts and the downloadable data.
$measurements = report();
$rates = [['Route', 'Phrust', 'FrankenPHP']];
foreach ($measurements['routes'] as $route) {
    $row = [$route['framework'].' `'.$route['path'].'`'];
    foreach (['Phrust','FrankenPHP'] as $name) {
        $m = $route['servers'][$name]['median'];
        $row[] = number_format($m['rps']).' req/s · '.number_format($m['pss_mib'],1).' MiB PSS · '
            .number_format($m['cycles_per_request']).' cycles/req';
    }
    $rates[] = $row;
}

return [
    'title' => 'Phrust vs FrankenPHP',
    'lead' => 'Both servers keep PHP applications warm and reset PHP sessions between requests. Phrust can isolate each worker in a separate process. FrankenPHP and Phrust’s in-process mode use threads in one process.',
    'sections' => [
        'processes' => [
            'Process isolation',
            'If a PHP extension crashes in a Phrust worker process, that request fails. The supervisor replaces the child while its siblings keep serving. A native crash on a PHP thread can stop the whole server. Your handler can catch ordinary PHP exceptions in either model.',
            ['Table', [
                ['Decision', 'Phrust', 'FrankenPHP'],
                ['Existing app', '`request-cycle` runs PHP startup and shutdown for each request.', 'Classic mode runs a fresh PHP request on a reusable thread.'],
                ['Warm workers', 'Separate child processes by default. Experimental `--in-process` uses thread-safe PHP (ZTS).', 'Each worker runs its own PHP script on a dedicated ZTS thread.'],
                ['Worker loop', '`phrust_handle_request()`', '`frankenphp_handle_request()`'],
                ['Request handoff', 'The default process pool uses Unix sockets. In-process threads pull from a shared queue.', 'Go dispatches work to PHP threads inside the same process.'],
                ['HTTP and TLS', 'A Rust HTTP/1.1 server behind a TLS reverse proxy.', 'Caddy handles HTTP and can manage HTTPS directly.'],
            ]],
            'A separate process isolates workers from one another. Two customers can still reach the same warm worker in sequence. For a fresh child on every request, Phrust also offers `fork-per-request`. Each child inherits the preloaded application and exits after one response.',
        ],
        'sessions' => [
            'Session isolation',
            'Suppose a customer adds an item to a cart. The next visitor should see an empty cart. When the first customer returns with the original cookie, the item should still be there.',
            'On a normal response, both runtimes finish any active PHP session. The session handler saves the cart before the runtime clears the worker’s copy. The next call to `session_start()` loads the session for the incoming cookie.',
            'Phrust runs its native cleanup after output handlers. It releases the session ID and `$_SESSION`, including after `session_write_close()` or `session_abort()`. A custom save handler registered at worker startup stays installed.',
            'FrankenPHP 1.12.7 also preserves custom handlers when PHP session support is visible at build time. Its fallback for a separately loaded session extension runs the module shutdown and startup hooks. That path drops handlers registered at worker startup. Check your build if you register a handler once.',
            'Both servers leave application state in your hands. A static property or long-lived service can still hold a customer from the last request. In Symfony, implement `ResetInterface` on those services and make sure the worker runs the framework reset between requests. In a custom worker, clear the references in `finally`.',
        ],
        'storage' => [
            'Sharing saved sessions',
            'Both servers can use your existing PHP session handler. On Phrust the optional `phrust` handler adds two local choices. Memory shares data across threads in one process. LMDB shares data across processes on one host and can survive a restart. Session cleanup works with the store disabled.',
            'If requests can land on several machines, use a handler backed by a shared service such as Redis. A local store on each machine would give a returning visitor different carts.',
        ],
        'test' => [
            'Try two visitors on one worker',
            'Save this as `index.php` in an empty directory. The worker deliberately leaves the session open so the runtime has to finish it. A boot ID shows whether all three requests reached the same application instance.',
            ['PHP', <<<'PHP'
<?php
$boot = bin2hex(random_bytes(4));
$visit = static function () use ($boot): void {
    session_start();
    $_SESSION['visits'] = ($_SESSION['visits'] ?? 0) + 1;
    printf("%s visits=%d\n", $boot, $_SESSION['visits']);
};

if (function_exists('phrust_handle_request')) {
    while (phrust_handle_request($visit)) {}
} else {
    while (frankenphp_handle_request($visit)) {}
}
PHP],
            'Run one server at a time from that directory with a writable PHP session directory. For Phrust use the following command.',
            ['Shell', 'phrust serve --listen 127.0.0.1:8181 --docroot . --mode worker --worker index.php --children 1'],
            'For FrankenPHP use the same file and one worker.',
            ['Shell', 'frankenphp php-server --listen 127.0.0.1:8181 --root . --worker "$PWD/index.php,1"'],
            'From a second terminal, send three requests. The first and last share a cookie jar. The middle request starts a new session.',
            ['Shell', <<<'SH'
jar=$(mktemp)
url=http://127.0.0.1:8181/index.php
curl -fsS -c "$jar" "$url"
curl -fsS "$url"
curl -fsS -b "$jar" "$url"
rm -- "$jar"
SH],
            'Expect one boot ID and visit counts of `1 → 1 → 2`. The middle result checks isolation. The final result checks persistence. If the ID changes, repeat with one worker and check for restarts.',
            'We observed this sequence locally with Phrust process workers, Phrust in-process workers and FrankenPHP 1.12.6. This checks PHP’s file sessions. Repeat it with your own handler and test the application’s cart separately.',
        ],
        'performance' => [
            'What the benchmarks measure',
            'These medians compare Phrust 1.0.0-rc1 in-process workers with FrankenPHP 1.12.7. Both ran PHP 8.5.9 ZTS with four workers, 64 connections and five 10-second rounds per route. The Phrust build loaded 36 PHP extensions and FrankenPHP loaded 78. PSS measures proportional memory after a run. Hardware cycles cover the server threads.',
            ['Table', $rates],
            'These routes skip sessions and storage. Measure a cart update or login on your own stack before using these figures to choose a server. For independent crash recovery, benchmark the Phrust process pool separately.',
        ],
    ],
    'links' => [
        '/benchmarks'=>'Explore all 20 benchmark runs',
        '/docs/modes'=>'Choose a Phrust execution mode',
        '/docs/storage'=>'Configure session storage',
        REPO.'/blob/HEAD/crates/phrust-sys/src/shim.c'=>'Phrust session cleanup',
        REPO.'/blob/HEAD/crates/phrust-sys/tests/sessions.rs'=>'Phrust session regression test',
        'https://frankenphp.dev/docs/internals/'=>'FrankenPHP thread architecture',
        'https://frankenphp.dev/docs/worker/'=>'FrankenPHP worker lifecycle',
        'https://github.com/php/frankenphp/blob/v1.12.7/frankenphp.c#L450-L519'=>'FrankenPHP 1.12.7 session cleanup',
        'https://github.com/php/frankenphp/blob/v1.12.7/frankenphp.c#L69-L80'=>'FrankenPHP shared extension fallback',
    ],
];
