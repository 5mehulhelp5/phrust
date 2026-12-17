<?php
declare(strict_types=1);

require_once __DIR__.'/ui.php';
require_once __DIR__.'/activity.php';
require_once __DIR__.'/emcube.php';
require_once __DIR__.'/modes.php';
require_once __DIR__.'/guides.php';
require_once __DIR__.'/discovery.php';
require_once __DIR__.'/mcp.php';

// Label, unit, decimal places and chart caption. Keep the CSV keys stable.
const METRICS = [
    'rps' => ['Throughput', 'req/s', 0, 'Higher is better'],
    'p50_ms' => ['p50', 'ms', 3, 'Median latency · Lower is better'],
    'p95_ms' => ['p95', 'ms', 3, '95th percentile latency · Lower is better'],
    'p99_ms' => ['p99', 'ms', 3, '99th percentile latency · Lower is better'],
    'pss_mib' => ['Memory', 'MiB', 1, 'Server PSS after each run · Lower is better'],
    'cycles_per_request' => ['CPU cycles', 'cycles/req', 0, 'Hardware cycles per request · Lower is better'],
    'cpu_us' => ['CPU time', 'µs/req', 1, 'Server CPU time per request · Lower is better'],
];

function report(): array
{
    static $data;
    return $data ??= json_decode(file_get_contents(ROOT.'/data/benchmarks.json'), true, flags: JSON_THROW_ON_ERROR);
}

function soakReport(): array
{
    static $data;
    return $data ??= json_decode(file_get_contents(ROOT.'/data/soak.json'), true, flags: JSON_THROW_ON_ERROR);
}

// Keep the full trace off the guide and search paths. Parse it once per worker.
function soakPoints(): array
{
    static $points;
    if (isset($points)) {
        return $points;
    }
    $file = fopen(ROOT.'/data/soak.csv', 'r');
    $fields = array_flip(fgetcsv($file, escape:''));
    $series = ['cycle'=>[], 'steady'=>[]];
    while (($row = fgetcsv($file, escape:'')) !== false) {
        $key = $row[$fields['worker_limit']] === '0' ? 'steady' : 'cycle';
        // SVG coordinates are elapsed seconds and KiB below the 12 MiB grid line.
        $series[$key][] = (float)$row[$fields['seconds']].','.(12288 - (int)$row[$fields['anon_kib']]);
    }
    fclose($file);
    return $points = array_map(fn($pairs) => implode(' ', $pairs), $series);
}

function asText(string $text, string $mime = 'text/plain'): void
{
    header("Content-Type: $mime; charset=utf-8");
    echo $text;
}

function exportCsv(array $report): void
{
    header('Content-Type: text/csv; charset=utf-8');
    header('Content-Disposition: attachment; filename="phrust-worker-runs.csv"');
    $file = fopen('php://output', 'w');
    fputcsv($file, ['framework','path','server','php','workers','connections','seconds','round','requests',...array_keys(METRICS),'cycles'], escape:'');
    foreach ($report['routes'] as $route) {
        foreach ($route['servers'] as $server=>$series) {
            foreach ($series['runs'] as $run) {
                // Normal PHP float-to-string conversion rounds to ini.precision.
                // Keep the CSV numeric values identical to the JSON samples.
                $metrics = array_map(fn($key) => json_encode($run[$key], JSON_THROW_ON_ERROR), array_keys(METRICS));
                fputcsv($file, [$route['framework'], $route['path'], $server, $report['php'],
                    $report['workers'], $report['connections'], $report['seconds'],
                    $run['round'], $run['requests'], ...$metrics, $run['cycles']], escape:'');
            }
        }
    }
    fclose($file);
}

function results(array $guides, string $query): array
{
    static $index;
    if ($index === null) {
        $index = [];
        $index['/benchmarks'] = ['Benchmarks', 'Throughput, latency, memory, CPU cycles, FrankenPHP comparison and raw data.', strtolower(benchmarkMarkdown(report()))];
        foreach ($guides as $url=>$guide) {
            $index[$url] = [$guide['title'], $guide['lead'], strtolower(markdown($guide))];
        }
    }
    $terms = array_unique(preg_split('/\s+/', strtolower($query), -1, PREG_SPLIT_NO_EMPTY));
    $matches = $scores = [];
    foreach ($index as $url=>[$title,$summary,$text]) {
        $weight = 0;
        foreach ($terms as $term) {
            if (!str_contains($text, $term)) {
                continue 2;
            }
            $weight += 10 * (int)str_contains(strtolower($title), $term) + min(8, substr_count($text, $term));
        }
        $matches[$url] = compact('url', 'title', 'summary');
        $scores[$url] = $weight;
    }
    if ($matches) {
        uksort($matches, static fn($a,$b) => $scores[$b] <=> $scores[$a]);
    }
    return array_values($matches);
}

// Prefer HTML for browsers and generic HTTP clients. A reader can also
// explicitly request Markdown at the same URL as the human-readable guide.
function wantsMarkdown(string $accept): bool
{
    $weights = [];
    foreach (explode(',', strtolower($accept)) as $part) {
        $params = array_map('trim', explode(';', $part));
        $type = array_shift($params);
        $weight = 1.0;
        foreach ($params as $param) {
            if (str_starts_with($param, 'q=')) {
                $weight = (float)substr($param, 2);
            }
        }
        $weights[$type] = $weight;
    }
    return ($weights['text/markdown'] ?? 0) > ($weights['text/html'] ?? 0);
}

function respond(): void
{
    $path = rawurldecode(explode('?', $_SERVER['REQUEST_URI'] ?? '/', 2)[0]);
    $path = rtrim($path, '/') ?: '/';
    $guides = guides();
    $report = report();
    $framework = ($_GET['framework'] ?? '') === 'laravel' ? 'laravel' : 'symfony';
    $metricParam = $_GET['metric'] ?? '';
    $metric = $path === '/benchmarks' && is_string($metricParam) && isset(METRICS[$metricParam]) ? $metricParam : 'rps';
    $setup = in_array($_GET['setup'] ?? '', ['cli', 'docker'], true) ? $_GET['setup'] : 'install';
    $alternate = '/llms.txt';
    $query = is_string($_GET['q'] ?? null) ? trim($_GET['q']) : '';

    header('X-Content-Type-Options: nosniff');
    header('Content-Type: text/html; charset=utf-8');
    header('Referrer-Policy: strict-origin-when-cross-origin');
    header('Link: '.DISCOVERY_LINKS);
    if ($path === '/mcp') {
        handleMcp();
        return;
    }
    if ($path === '/discovery/search' || $path === '/.well-known/search') {
        handleAgentSearch();
        return;
    }
    if (!in_array($_SERVER['REQUEST_METHOD'] ?? 'GET', ['GET', 'HEAD'], true)) {
        header('Allow: GET, HEAD');
        http_response_code(405);
        asText("Method not allowed\n");
        return;
    }
    if (in_array($path, ['/search', '/search.json'], true)
        && !validQuery($_GET['q'] ?? '')) {
        http_response_code(400);
        asText("Expected a single UTF-8 search query of up to 256 bytes.\n");
        return;
    }
    if (discovery($path)) {
        return;
    }
    switch ($path) {
        case '/llms.txt':
        case '/llms-full.txt':
            asText(agentIndex($guides, $path === '/llms-full.txt'));
            return;
        case '/activity.json':
            asText(file_get_contents(ROOT.'/data/activity.json'), 'application/json');
            return;
        case '/benchmarks.json':
            asText(file_get_contents(ROOT.'/data/benchmarks.json'), 'application/json');
            return;
        case '/benchmarks.csv':
            exportCsv($report);
            return;
        case '/index.md':
            asMarkdown(homepageMarkdown());
            return;
        case '/benchmarks.md':
            asMarkdown(benchmarkMarkdown($report));
            return;
        case '/benchmarks/modes.json':
            asText(json_encode(modeReport(), JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), 'application/json');
            return;
        case '/benchmarks/modes.csv':
            header('Content-Disposition: attachment; filename="phrust-rc2-modes.csv"');
            asText(file_get_contents(ROOT.'/data/modes.csv'), 'text/csv');
            return;
        case '/benchmarks/soak.json':
            asText(file_get_contents(ROOT.'/data/soak.json'), 'application/json');
            return;
        case '/benchmarks/soak.csv':
            header('Content-Disposition: attachment; filename="phrust-zts-soak-2026-12-14.csv"');
            asText(file_get_contents(ROOT.'/data/soak.csv'), 'text/csv');
            return;
        case '/benchmarks/emcube.json':
            asText(file_get_contents(ROOT.'/data/emcube.json'), 'application/json');
            return;
        case '/benchmarks/emcube.csv':
            header('Content-Disposition: attachment; filename="phrust-emcube-24h.csv"');
            asText(file_get_contents(ROOT.'/data/emcube.csv'), 'text/csv');
            return;
        case '/search.json':
            asText(json_encode(results($guides, $query), JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), 'application/json');
            return;
        case '/robots.txt':
            asText(robots());
            return;
        case '/sitemap.xml':
            $file = ROOT.'/data/sitemap.xml';
            asText(is_file($file) ? file_get_contents($file) : sitemap(), 'application/xml');
            return;
        case '/':
            $alternate = '/index.md';
            $title = 'Phrust — The PHP server built in Rust';
            $description = 'Run PHP applications with a Rust HTTP server and embedded PHP. Compare worker benchmarks, start a project and test your configuration.';
            $view = 'home';
            break;
        case '/benchmarks':
            $title = 'PHP worker benchmarks · Phrust';
            $description = 'Compare throughput, latency, memory and CPU cycles for Phrust and FrankenPHP on Symfony and Laravel. Download all 20 runs.';
            $alternate = '/benchmarks.md';
            $view = 'benchmarks';
            break;
        case '/search':
            $title = 'Search · Phrust';
            $description = 'Search Phrust documentation, tests and benchmarks.';
            $matches = results($guides, $query);
            $view = 'search';
            header('X-Robots-Tag: noindex');
            header('Vary: Accept');
            if (wantsMarkdown($_SERVER['HTTP_ACCEPT'] ?? '')) {
                asMarkdown(searchMarkdown($query));
                return;
            }
            break;
        default:
            if (str_ends_with($path, '.md') && isset($guides[substr($path, 0, -3)])) {
                asMarkdown(markdown($guides[substr($path, 0, -3)]));
                return;
            }
            if (isset($guides[$path])) {
                $guide = $guides[$path];
                $title = $guide['title'].' · Phrust';
                $description = $guide['lead'];
                $alternate = $path.'.md';
                $view = match ($path) {
                    '/activity' => 'activity',
                    '/compare', '/about', '/benchmarks/soak', '/benchmarks/emcube', '/benchmarks/modes' => 'feature',
                    default => 'guide',
                };
            } else {
                http_response_code(404);
                $title = 'Page not found · Phrust';
                $description = 'Find the Phrust documentation or return to the homepage.';
                $view = 'missing';
            }
    }
    if ($alternate !== '/llms.txt') {
        header('Link: <'.$alternate.'>; rel="alternate"; type="text/markdown"', false);
        header('Vary: Accept');
        if (wantsMarkdown($_SERVER['HTTP_ACCEPT'] ?? '')) {
            asMarkdown($path === '/' ? homepageMarkdown() : (isset($guide) ? markdown($guide) : benchmarkMarkdown($report)));
            return;
        }
    }
    require ROOT.'/views/layout.php';
}
