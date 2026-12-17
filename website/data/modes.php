<?php
declare(strict_types=1);

$study = modeReport();
$interpret = static function (string $app) use ($study): string {
    $routes = $study['apps'][$app]['routes'];
    $rps = static fn(string $route, string $key) => $routes[$route]['results'][$key]['median_rps'];
    $change = 100 * ($rps('json','amp20') / $rps('json','zts') - 1);
    $factor = $rps('lookup','amp20') / $rps('lookup','zts');
    return sprintf('Against regular in-process workers, 20 AMPHP slots per worker changed JSON throughput by %+.1f%%. The route with a 20 ms HTTP wait and a database read handled %.1f× as many requests per second.', $change, $factor);
};

return [
    'title'=>'Throughput by mode',
    'lead'=>'Compare Magento requests per second with full-page caching off. Test how workers and experimental AMPHP handle JSON and HTTP waits in Symfony and Laravel.',
    'sections'=>[
        'magento'=>[
            'Magento with FPC off',
            'Median req/s for three storefront pages on Magento 2.4.9. Eight clients kept separate guest sessions. We timed the HTML response alone, excluding images, CSS and JavaScript.',
            ['Table', modeTable('magento')],
            'Both worker modes improved on request-cycle across all three pages. The two worker ranges overlapped on every page, so these runs give no clear winner between them.',
            'Request-cycle runs the usual `pub/index.php` bootstrap on each request. The other rows use emCube to keep Magento warm and reset request state. This comparison measures both the application lifecycle and the choice of Phrust mode.',
            'We checked `bin/magento cache:status` before and after the test. Both checks returned `full_page: 0`. OPcache and other Magento caches stayed enabled. No reverse proxy served cached pages.',
            'AMPHP is unavailable for this storefront. The experimental driver supports JSON replies up to 64 KiB and lacks the session and cookie APIs these pages need. Overlapping Magento dispatch on a shared worker also risks mixing request state.',
        ],
        'symfony'=>[
            'Symfony 7.4.16',
            'Median req/s through a small Symfony FrameworkBundle application with 96 connections. The controller returns JSON on both routes.',
            ['Table', modeTable('symfony')],
            $interpret('symfony'),
        ],
        'laravel'=>[
            'Laravel 13.26.1',
            'Median req/s through a small Laravel Foundation application with 96 connections. It uses the same clients, upstream services and response checks as Symfony.',
            ['Table', modeTable('laravel')],
            $interpret('laravel'),
        ],
        'slots'=>[
            'Why the wait matters',
            'A regular worker finishes one request before starting the next. With four workers, at most four requests wait for an upstream service at once. AMPHP can suspend a waiting handler and start another on the same thread. One slot per worker controls for the driver change. Five slots allow 20 requests in flight, and 20 slots allow 80.',
            'On `/bench/json` the controller answers immediately. On `/bench/lookup` a local HTTP service deliberately waits 20 ms, then the app reads one indexed MariaDB row. The database adds no artificial delay. All modes use the same HTTP and SQL client libraries.',
            'Both operations finish before framework dispatch. Only one request enters a given kernel at a time. The extra throughput depends on asynchronous clients and spare upstream capacity. It does not predict gains for blocking PDO calls, CPU-heavy routes or a Magento checkout.',
        ],
        'method'=>[
            'How we measured',
            'On 16 December 2026 we ran the same local Phrust 1.0.0-rc2 preview build with four PHP 8.5.13 ZTS workers and OPcache on an Intel Core Ultra 7 265K. The installer still ships RC1. Each row uses the median of three measured runs per route. Compare modes within a column because the workloads and resource limits differ.',
            'Request-cycle rebuilds the app on each request. Process workers reuse the app in four separate PHP processes. In-process workers use four PHP threads inside Phrust. AMPHP uses those four threads with the selected number of slots per thread.',
            'Magento ran in a private copy with 436 products and a four-CPU quota shared by the server, database, Redis, search service and clients. Each round rotated both mode and page order. We restarted the server for each mode and warmed each page for two seconds before timing five seconds plus outstanding requests. Each response had to pass status, title, page content and guest session checks.',
            'For Symfony and Laravel we pinned Phrust to CPUs 0–3, the HTTP service to 4–5, MariaDB to 6–7 and the oha client to 8–15. We disabled JIT, rotated mode order and alternated framework order. Each sample started a fresh server. Each JSON run used 0.6 seconds of warmup and three seconds of load plus time to finish outstanding requests.',
            'For HTTP + SQL we warmed each configuration with 25 requests per available slot, then measured 125 per slot. That gives 500, 2,500 or 10,000 completed requests per run with about the same duration. The load generator used 96 persistent HTTP/1.1 connections on loopback throughout.',
            'Separate probes checked 24 distinct POST requests in each framework and mode combination. During measurement we checked HTTP status, total response bytes and upstream call counts, plus the full JSON response before and after each run.',
        ],
        'data'=>[
            'Check the numbers',
            'All '.number_format($study['requests']).' timed requests returned HTTP 200 across 99 samples. Each CSV row contains a completed request count (`n`), elapsed seconds, requests per second, p95 latency in milliseconds and HTTP 200 count. The `zts` rows are regular in-process workers. Only `amphp` rows enable the experimental scheduler.',
            'Divide requests by elapsed seconds within each run. Sort the three rates for one application, route, mode and slot count and take the middle value. Chart bars start at zero and scale to the fastest median for the selected route. The multiplier uses that route’s request-cycle median as the baseline.',
            'These short throughput tests cover a single machine. The separate 24-hour emCube report covers sustained load and session checks. The earlier AMPHP slot study and the RC1 comparison with FrankenPHP used different test plans.',
        ],
    ],
    'links'=>[
        '/benchmarks/modes.csv'=>'All 99 timed runs (CSV)',
        '/benchmarks/modes.json'=>'Medians and individual runs (JSON)',
        '/docs/amphp'=>'Experimental AMPHP guide',
        '/docs/modes'=>'Choose an execution mode',
        '/benchmarks/emcube'=>'24-hour emCube soak',
        '/benchmarks'=>'RC1 vs FrankenPHP',
    ],
];
