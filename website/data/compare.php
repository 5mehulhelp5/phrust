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
    'lead' => 'Both servers create the PHP handler once per worker. On each request the runtime calls it with fresh request data. Only the name of the loop function changes in this example.',
    'workers' => [
        'Phrust' => [
            'code' => rtrim(file_get_contents(__DIR__.'/worker-comparison/phrust/index.php')),
            'description' => 'Each worker runs in a separate process by default. Use `--in-process` to run PHP threads inside the Rust server.',
        ],
        'FrankenPHP' => [
            'code' => rtrim(file_get_contents(__DIR__.'/worker-comparison/frankenphp/index.php')),
            'description' => 'Each worker runs on a dedicated PHP thread inside Caddy. Go dispatches incoming requests to the workers.',
        ],
    ],
    'example' => '/assets/phrust-worker-comparison.zip',
    'gallery' => [
        '/assets/gallery/04-phrust-worker-code.png' => 'PHP workers side by side',
        '/assets/gallery/02-phrust-vs-frankenphp.png' => 'Worker benchmarks',
        '/assets/gallery/01-phrust-php-in-rust.png' => 'The PHP server built in Rust',
        '/assets/gallery/03-phrust-quick-start.png' => 'Quick start',
    ],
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
            'The code above creates `$boot` once per worker. On every request, `session_start()` loads the visitor’s counter. The response prints the boot ID and the new count. Both servers finish the open PHP session when the response ends.',
            'Unpack the example ZIP. With both servers, Bash and curl on your PATH, run `bash test.sh` from the extracted directory to test all three configurations. Phrust needs a thread-safe PHP build for the in-process test.',
            'To run the example manually, start one server at a time from the extracted directory. Start with one Phrust process worker. Append `--in-process` to the serve command to use a PHP thread instead.',
            ['Shell', '(cd phrust && phrust serve --listen 127.0.0.1:8181 --docroot . --mode worker --worker index.php --children 1)'],
            'For FrankenPHP, run one worker on the same address.',
            ['Shell', '(cd frankenphp && frankenphp php-server --listen 127.0.0.1:8181 --root . --worker "$PWD/index.php,1")'],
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
            'We verified this sequence with Phrust 1.0.0-rc1 on PHP 8.5.13 ZTS in both worker modes and FrankenPHP 1.12.7 on PHP 8.5.9 ZTS. This checks PHP’s file sessions. Repeat it with your own handler and test the application’s cart separately.',
        ],
        'performance' => [
            'What the benchmarks measure',
            'These medians compare Phrust 1.0.0-rc1 in-process workers with FrankenPHP 1.12.7. Both ran PHP 8.5.9 ZTS with four workers, 64 connections and five 10-second rounds per route. The Phrust build loaded 36 PHP extensions and FrankenPHP loaded 78. PSS measures proportional memory after a run. Hardware cycles cover the server threads.',
            ['Table', $rates],
            'These routes skip sessions and storage. Measure a cart update or login on your own stack before using these figures to choose a server. For independent crash recovery, benchmark the Phrust process pool separately.',
        ],
    ],
    'links' => [
        '/activity'=>'Compare GitHub activity',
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
