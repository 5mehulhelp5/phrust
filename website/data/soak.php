<?php
// The same checked measurements drive the HTML, Markdown and graph.
$runs = soakReport();
$archive = '/assets/phrust-soak-2026-12-14.zip';
$total = number_format(array_sum(array_column($runs, 'requests')));
$steady = $runs['steady'];
$results = [['Measurement', 'Recycling', 'Continuous']];
foreach ([
    'Client requests' => 'requests',
    'Worker boots' => 'boots',
    'Cache evictions' => 'evictions',
    'Anonymous PSS at 1 min' => 'warm_anon_kib',
    'Anonymous PSS at 8 h' => 'last_anon_kib',
    'Change in anonymous PSS' => 'growth_kib',
    'Peak anonymous PSS' => 'high_anon_kib',
    'Peak total PSS' => 'high_pss_kib',
    'Peak file descriptors' => 'max_fds',
    'Request failures' => 'request_failures_total',
    'Worker timeouts' => 'worker_timeouts_total',
    'Queue rejections' => 'queue_rejections_total',
    'Rejected cache writes' => 'cache_rejected_sets_total',
    'Rejected session writes' => 'sessions_rejected_sets_total',
] as $label=>$key) {
    $row = [$label];
    foreach (['cycle', 'steady'] as $name) {
        $run = $runs[$name];
        $value = $run[$key] ?? $run['final'][$key] ?? $run['errors'][$key];
        $row[] = number_format($value).(str_ends_with($key, '_kib') ? ' KiB' : '');
    }
    $results[] = $row;
}

return [
    'title' => 'Eight-hour worker soak test',
    'lead' => "Two Phrust servers running PHP 8.5.13 ZTS handled $total requests in eight hours with zero request failures. One recycled each worker every 5,000 requests. The other kept the same four PHP workers running for all ".number_format($steady['requests']).' requests.',
    'archive' => $archive,
    'sections' => [
        'results' => [
            'Results by worker lifetime',
            'Both runs passed. From the first minute to hour eight, anonymous PSS rose by '.number_format($runs['cycle']['growth_kib']).' KiB with recycling and '.number_format($steady['growth_kib']).' KiB without it. Each server’s shared counter matched its eight clients’ combined request count. Session IDs and request sequences stayed consistent. Both servers passed their final readiness check and shut down cleanly.',
            ['Table', $results],
            'Worker boots count PHP script instances that served at least one client request. Client totals exclude the final counter query. We sampled memory and open file descriptors about every 30 seconds, so brief spikes may fall between samples.',
        ],
        'memory' => [
            'Why run without recycling?',
            'Restarting a worker can release memory that would otherwise accumulate. We disabled recycling in the second run to see what happened when the same four workers handled every request.',
            'Anonymous PSS measures the server’s share of resident anonymous memory, including the heap. It excludes file-backed pages. From the first minute to hour eight, anonymous PSS rose by '.number_format($steady['growth_kib']).' KiB in the continuous run. Its median was '.number_format($steady['hourly'][1]['median_anon_kib']).' KiB in hour two and '.number_format($steady['hourly'][7]['median_anon_kib']).' KiB in hour eight.',
            'Neither trace shows sustained growth over the eight hours. A slower leak or different application workload could produce a different result. In-process ZTS workers remain experimental. A crash in a native extension can still stop the entire server.',
        ],
        'method' => [
            'What the test exercised',
            'We ran Phrust 1.0.0-rc1 with PHP 8.5.13 ZTS on Ubuntu 26.04.1 LTS, Linux x86-64. The runs started together on 13 December 2026 at 21:13 UTC. Each server used four in-process PHP threads and eight persistent HTTP clients on loopback.',
            'Each client kept 8 KiB of data in a separate session. On every response the client checked its session ID, sequence number and data length. Each server had a 1 MiB session store and a 2 MiB in-memory cache. Five-second cache keys competed for space, forcing '.number_format(array_sum(array_column($runs, 'evictions'))).' evictions across both servers. The handler checked cached values on hits and incremented a permanent shared counter.',
            'The test failed if anonymous PSS grew by 16 MiB or more after the first minute, or if open file descriptors increased by more than 12. It also checked the store budgets, errors, worker boots and exact request counts.',
            'Each server shared a one-CPU quota with its Python load generator. These counts describe the stability workload. The Symfony and Laravel speed benchmarks used different applications, PHP builds and CPU allocations.',
        ],
        'reproduce' => [
            'Repeat the test',
            'From a source checkout with the ZTS release built, run these commands in separate terminals inside the Linux development image. For a quick check, replace `28800` with `20`. Both files should end with `"passed": true` after shutdown.',
            ['Shell', 'python3 tests/store_soak.py target/zts/release/phrust 28800 > target/recycling.jsonl'],
            ['Shell', 'python3 tests/store_soak.py target/zts/release/phrust 28800 --requests-per-child 0 > target/continuous.jsonl'],
            'The ZIP includes the original logs, checksums, test scripts and an offline chart. After extracting it, run `python3 analyse.py --final` from the directory containing the script to validate the logs and regenerate the JSON and CSV files.',
            'Repeat with your application’s reset hooks, extensions, database connections and traffic patterns before deploying.',
        ],
    ],
    'links' => [
        '/benchmarks/emcube'=>'24-hour emCube soak and guest cart checks',
        '/testing#soak'=>'Build and run the test',
        REPO.'/blob/21270d6a78068826f93a24f93b6cf6df871b7852/tests/store_soak.py'=>'Test harness on GitHub',
        '/benchmarks/soak.json'=>'Summary and per-client counts (JSON)',
        '/benchmarks/soak.csv'=>'Measured samples (CSV)',
        $archive=>'Raw logs, scripts and report (ZIP)',
        '/benchmarks'=>'Symfony and Laravel benchmarks',
    ],
];
