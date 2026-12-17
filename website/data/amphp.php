<?php
declare(strict_types=1);

return [
    'title' => 'AMPHP',
    'label' => 'Experimental',
    'lead' => 'While one request waits for an HTTP response or database query, the same PHP worker can start another. Keep each request’s data local so either response can finish first.',
    'sections' => [
        'how-it-works' => [
            'Two requests, one PHP thread',
            'Phrust handles incoming HTTP in Rust. Each PHP thread runs a Revolt event loop. The scheduler runs handlers in PHP Fibers, which let a function pause and resume. AMPHP provides timers and clients that know how to pause.',
            'Imagine a EUR quote that waits 20 ms. A PLN quote arrives 5 ms later and waits 5 ms. With two slots the worker finishes the PLN reply at 10 ms and the EUR reply at 20 ms. With one slot it finishes both by 25 ms. Only one Fiber executes PHP code at a time on that thread.',
            'This helps when waiting for a service dominates the request. A blocking PDO query, `usleep()` or a long calculation still occupies the worker. Enabling AMPHP cannot convert blocking calls.',
        ],
        'build' => [
            'Build the experimental driver',
            'This driver requires a source checkout containing `experiments/rc2/async`. The public installer omits the experimental driver. Run the following from the repository root in a Rust build environment with embedded PHP 8.5 ZTS, matching PHP headers and Composer using PHP 8.5.',
            ['Shell', <<<'SH'
composer install --working-dir=experiments/rc2/async \
  --no-dev --no-plugins --no-scripts
cargo build --locked --release -p phrust --features amphp
SH],
            'The optional feature builds the Rust and PHP bridge. Composer installs AMPHP and Revolt for the example. For a Docker build, follow `experiments/rc2/README.md` and run the server and curl commands inside the same container.',
        ],
        'configure' => [
            'Start with two slots',
            'The checkout includes `experiments/rc2/async/quote.toml`. One worker with two slots makes state mix-ups easier to reproduce.',
            ['TOML', <<<'TOML'
[server]
listen = "127.0.0.1:8181"
request_timeout = 3
shutdown_grace = 4

[php]
handler = "experiments/rc2/async/quote.php"
worker = "experiments/rc2/async/quote.php"

[pool]
mode = "worker"
in_process = true
request_format = "native"
children = 1
amphp = true
amphp_concurrency = 2
TOML],
            '`children` counts PHP threads. `amphp_concurrency` limits active requests per thread from 1 to 32 and defaults to 1. Four workers with five slots can have 20 requests in flight. If every worker has a client pool of five connections, budget for up to 20 connections per service.',
            'AMPHP defaults to off. This example requires its scheduler. For a worker you can switch between both drivers, see `experiments/rc2/async/demo.php` and its `phrust.toml`.',
            'The scheduler runs continuously inside one PHP request. Phrust sets `max_execution_time=0` for this driver after applying your settings. Use `server.request_timeout` for HTTP deadlines and give each outgoing operation a timeout. Avoid changing the PHP timer in a handler because it affects every slot.',
        ],
        'worker' => [
            'Write a request handler',
            'The complete worker below is `experiments/rc2/async/quote.php`. Phrust boots the script once per worker. The scheduler calls the closure for every request and matches the returned status and JSON body to that request.',
            ['PHP', <<<'PHP'
<?php
declare(strict_types=1);

require dirname(__DIR__).'/app.php';
require __DIR__.'/vendor/autoload.php';
require __DIR__.'/AmpScheduler.php';

// One immutable price list per worker. Amounts are in minor units.
$prices = ['EUR' => 1200, 'PLN' => 5100];

$handle = static function (Input $request) use ($prices): array {
    $currency = $request->header('X-Currency');
    if (!isset($prices[$currency])) {
        return [400, '{"error":"Use EUR or PLN"}'];
    }

    // Simulate waiting for a service. Another request can run here.
    Amp\delay($currency === 'EUR' ? 0.020 : 0.005);

    return [200, json_encode([
        'currency' => $currency,
        'amount' => $prices[$currency],
    ], JSON_THROW_ON_ERROR)];
};

(new AmpScheduler(phrust_amphp_concurrency(), $handle))->run();
PHP],
            'The price list is captured by value and never modified. Each invocation has its own `$request` and `$currency`, including across `Amp\delay()`. No request values survive in the worker after the handler returns. A real lookup would use an async client with a deadline in place of the timer.',
            'Read method, path, query, headers and body from `Input`. Return `[status, jsonString]`. Avoid `echo`, `header()` and writing to `$_SERVER`, `$_SESSION` or static properties. A worker-wide “current currency” can change while a Fiber is waiting.',
        ],
        'test' => [
            'Run the example',
            'From the repository root, start the worker. Use a second terminal in the same environment for the requests.',
            ['Shell', <<<'SH'
"${CARGO_TARGET_DIR:-target}/release/phrust" serve \
  --config experiments/rc2/async/quote.toml
SH],
            ['Shell', <<<'SH'
curl -fsS -H 'X-Currency: EUR' http://127.0.0.1:8181/quote &
curl -fsS -H 'X-Currency: PLN' http://127.0.0.1:8181/quote &
wait
SH],
            'Expect `{"currency":"EUR","amount":1200}` and `{"currency":"PLN","amount":5100}` in either order. An unsupported currency returns HTTP 400. Stop the server with Ctrl+C.',
            'For a repeatable check with Python 3, run the following in the same build environment. The test starts its own server on a free port, verifies 201 responses including errors and checks that two slots were active at once.',
            ['Shell', <<<'SH'
LAB_BIN="${CARGO_TARGET_DIR:-target}/release" \
  python3 -B experiments/rc2/async/check_quote.py
SH],
        ],
        'cleanup' => [
            'What to reset between requests',
            'Ordinary workers can clean up after each request before the next one starts. With AMPHP, a second request may already be running. Resetting a shared object while another Fiber still needs it can change that Fiber’s answer.',
            ['Table', [
                ['Lifetime', 'Examples', 'Rule'],
                ['Worker', 'Read-only configuration, async client pools', 'Boot once. Share only clients designed for concurrent use.'],
                ['Request', 'Currency, tenant, request body, database lease', 'Use local variables. Release leases and close streams in `finally`, including on errors.'],
                ['Framework dispatch', 'Shared kernel, request stack, scoped services', 'Finish async work first. Enter the kernel once, return the result and reset state before another dispatch.'],
            ]],
            'Here is the synchronous part of the Symfony example. The caller has already finished its HTTP and SQL lookups and built a fresh request. The kernel and service resetter belong to one worker.',
            ['PHP', <<<'PHP'
try {
    $response = $kernel->handle($request, catch: false);
    $kernel->terminate($request, $response);
    return $response;
} finally {
    $resetter->reset();
}
PHP],
            'Keep this entire section free of suspension points, including middleware and termination hooks. Our sample rejects overlapping kernel calls. Its Laravel equivalent runs `forgetScopedInstances()` and `Facade::clearResolvedInstances()` in `finally`. Review any application singletons separately.',
            'Do not run overlapping Magento or emCube dispatches on the same worker. In a component test, holding 80 requests after writing to a shared currency context left only four correct replies. Waiting before touching that context gave 80 correct replies. This tested one component with synthetic data. Storefront, cart and checkout compatibility remain unverified.',
        ],
        'measurements' => [
            'Earlier AMPHP slot comparison',
            'Median requests per second across three local runs with 96 connections, PHP 8.5.13 ZTS and four PHP workers. Each lookup waits 20 ms for a local HTTP service and reads a MariaDB row before entering a warm, stateless framework kernel.',
            ['Table', [
                ['Pool', 'Symfony lookup', 'Laravel lookup'],
                ['Regular', '182', '181'],
                ['5 slots each', '866', '858'],
                ['20 slots each', '3,602', '3,577'],
            ]],
            'More slots allow more simultaneous calls upstream. On immediate JSON, four regular workers reached 40,151 requests/s on Symfony and 27,864 on Laravel. Four workers with 20 slots each reached 41,776 and 28,565. Measure your own route before changing the limit.',
            'See `docs/rc2-multi.md` for latency, CPU, memory and methodology. The 60 samples are in `bench/results/2026-12-16-rc2-multi.csv`.',
        ],
        'limits' => [
            'Where to keep regular workers',
            'This experimental driver accepts loopback traffic only. It supports JSON replies and limits both request and response bodies to 64 KiB. PHP session startup, common header and cookie APIs, worker recycling, the status listener, shared storage and additional pools are unavailable.',
            'Keep regular workers for applications that need these features. Start unmodified Magento and WordPress in request-cycle mode. Before increasing concurrency, test unique request markers, reversed completion order, failed lookups, timeouts, disconnects and shutdown while every slot is busy.',
        ],
    ],
    'links' => ['/benchmarks/modes'=>'Compare all RC2 modes by route', '/assets/rc2-amphp.csv'=>'Earlier AMPHP slot study (60 samples, CSV)', '/docs/workers'=>'Regular PHP workers', '/docs/configuration#pool'=>'Worker configuration', '/testing'=>'Testing your application'],
];
