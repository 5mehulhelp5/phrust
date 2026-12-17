<?php
$run = emcubeReport()['soak'];
$browser = emcubeReport()['chromium'];
$latency = [['Workload', 'Requests', 'p50', 'p95', 'p99']];
foreach (['zts'=>'In-process storefront', 'pool'=>'Process storefront', 'graphql'=>'GraphQL', 'rest'=>'REST'] as $scope=>$label) {
    $values = $run['latency'][$scope];
    $latency[] = [$label, number_format($values['count']), $values['p50_ms'].' ms', $values['p95_ms'].' ms', $values['p99_ms'].' ms'];
}
$memory = [['Anonymous PSS', 'Hour 1', 'Hour 24', 'Peak']];
foreach (['zts'=>'In-process', 'pool'=>'Processes + APIs'] as $scope=>$label) {
    $hours = $run[$scope]['hourly_median_anon_kib'];
    $memory[] = [$label, ...array_map(fn($kib) => number_format($kib / 1024, 1).' MiB', [$hours[0], $hours[23], $run[$scope]['peak_anon_kib']])];
}
$filled = array_sum(array_column($browser['checks'], 'filled'));
$empty = array_sum(array_column($browser['checks'], 'empty'));
$turnover = array_sum(array_column($browser['checks'], 'recycles'));
$total = number_format($run['requests']);
$ready = number_format($run['sample_count']);
$adds = number_format($run['pages']['add']);

return [
    'title' => '24-hour emCube soak test',
    'lead' => "Phrust handled $total requests on a copy of the emCube Magento store. All $ready readiness checks passed. The clients verified $adds guest cart writes and saw zero unexpected HTTP responses.",
    'sections' => [
        'results' => [
            'A day of storefront traffic',
            'From 14 December at 17:47 UTC to the same time on 15 December 2026, eight HTTP clients browsed the store. Four used in-process PHP threads and four used separate worker processes. Additional clients exercised carts, GraphQL and REST. The server counters matched the client totals for all four workloads. Both servers shut down cleanly.',
            ['Table', $latency],
            'The clients received '.number_format($run['statuses'][200]).' successful pages and API responses, '.number_format($run['statuses'][404]).' deliberate 404s for a missing page and '.$adds.' redirects after adding products. They checked the resulting baskets '.number_format($run['pages']['basket']).' times. The table shows latency percentiles across the whole run.',
        ],
        'bursts' => [
            'Why latency spiked every ten minutes',
            'The clients spent one minute browsing at full speed, eight minutes pausing between pages and one quiet minute making a request every 2.5 seconds per client. After each of the 144 bursts, the next minute’s p95 fell on both storefronts.',
            'The median of the busy minutes’ p95 values was 476 ms in-process and 483 ms with separate processes. During paced browsing those medians were 249 ms and 248 ms. Select p95 and the last hour to see individual bursts. Select Recycles to inspect worker turnover on the same timeline.',
        ],
        'memory' => [
            'Memory and worker recycling',
            ['Table', $memory],
            'The hourly figures are medians. The peak is the highest one-minute sample. Anonymous proportional set size (PSS) measures each server’s share of resident anonymous memory across its process tree. The process server also hosted the two API workers.',
            'The application recycled workers every '.number_format($run['worker_limit']).' requests. We recorded '.$run['counters']['zts_recycle'].' in-process recycles and '.$run['counters']['pool_recycle'].' process recycles. The early memory drop coincided with the first API worker turnover. We saw no sustained growth under this policy. Recycling can mask a slow leak.',
        ],
        'chromium' => [
            'Separate test with three Chromium clients',
            'A shorter run on a patched build checked guest session isolation. Three remote machines ran headless Chromium against a single store. Twelve browser profiles switched between both worker modes for 30 rounds. Nine held different carts and three stayed empty. Six fresh profiles then checked for empty carts.',
            'All '.($filled+$empty).' cart views matched the expected contents, including '.$filled.' filled and '.$empty.' empty views. The mini-cart counts matched every time. The browsers also checked 24 new tabs. We saw no cart contents cross profiles during '.$turnover.' worker recycles with a '.$browser['worker_limit'].'-request limit.',
            'The browser checks covered guest carts. Signed-in customers, simultaneous writes to the same cart, checkout and payments were outside the test.',
        ],
        'timer' => [
            'What the browser test caught',
            'An earlier browser run passed its cart checks but logged PHP errors at shutdown. A PHP execution timer kept counting while an in-process worker waited for a request. The test build pauses that timer while the worker is idle and starts the next handler with its configured time budget.',
            'The patched build passed the browser checks and shut down cleanly after '.$browser['idle_seconds'].' seconds idle. The 24-hour soak ran on the earlier revision. A full day with the timer fix remains unverified.',
            'The published RC1 binary does not include this test patch. In-process ZTS workers remain experimental.',
        ],
        'method' => [
            'Test environment and data',
            'The soak used Phrust 1.0.0-rc1 at revision `'.substr($run['revision'], 0, 7).'` and a custom PHP 8.5.13 ZTS build with the extensions required by emCube. The clone used selected catalog and storefront data and started with no customers, orders or carts. Full-page caching was off.',
            'Each server ran two storefront workers. Dedicated processes served GraphQL and REST. Both servers shared CPU, MySQL, Redis and OpenSearch. The workload measures stability under those conditions. Use the separate Symfony and Laravel benchmarks for throughput comparisons.',
            'The CSV has four rows per minute. Requests, cart additions and recycles are cumulative. Latency percentiles cover each minute. Memory, open files and readiness apply to whole server instances. API rows leave those fields blank. The JSON separates the full-day run from the patched Chromium checks.',
        ],
    ],
    'links' => [
        '/benchmarks/modes#magento'=>'RC2 storefront throughput with FPC off',
        '/benchmarks/emcube.csv'=>'Minute samples (CSV)',
        '/benchmarks/emcube.json'=>'Soak and browser summaries (JSON)',
        REPO.'/tree/'.$run['revision']=>'Phrust revision used for the soak',
        '/benchmarks/soak'=>'Eight-hour cache and worker soak',
        '/testing'=>'Test your own application',
        '/benchmarks'=>'Symfony and Laravel benchmarks',
    ],
];
