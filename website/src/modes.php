<?php
declare(strict_types=1);

const MODE_NAMES = [
    'request-cycle'=>'Request-cycle', 'process'=>'Process workers', 'zts'=>'In-process workers',
    'amp1'=>'AMPHP · 1 slot', 'amp5'=>'AMPHP · 5 slots', 'amp20'=>'AMPHP · 20 slots',
];
const MODE_ROUTES = [
    'magento'=>['home'=>'Homepage', 'category'=>'Category', 'product'=>'Product'],
    'symfony'=>['json'=>'JSON', 'lookup'=>'HTTP + SQL'],
    'laravel'=>['json'=>'JSON', 'lookup'=>'HTTP + SQL'],
];

function modeRate(float $rps): string
{
    return number_format($rps, 2, '.', ',');
}

// Group the same raw file served to readers. Keep the order of the three runs
// and use an independent median for each route and mode.
function modeReport(): array
{
    static $report;
    if (isset($report)) {
        return $report;
    }
    $file = fopen(ROOT.'/data/modes.csv', 'r');
    $columns = fgetcsv($file, escape:'');
    $runs = [];
    $total = 0;
    while ($row = fgetcsv($file, escape:'')) {
        $r = array_combine($columns, $row);
        $key = $r['mode'] === 'amphp' ? 'amp'.$r['slots'] : $r['mode'];
        $total += (int)$r['n'];
        $runs[$r['app']][$r['route']][$key][(int)$r['run']] = [
            'run'=>(int)$r['run'], 'requests'=>(int)$r['n'], 'seconds'=>(float)$r['seconds'],
            'rps'=>(float)$r['rps'], 'p95_ms'=>(float)$r['p95_ms'], 'http_200'=>(int)$r['http_200'],
        ];
    }
    fclose($file);
    $apps = [];
    foreach (MODE_ROUTES as $app=>$routes) {
        $shop = $app === 'magento';
        $apps[$app] = ['connections'=>$shop ? 8 : 96, 'full_page_cache'=>false,
            'version'=>match ($app) {'magento'=>'2.4.9', 'symfony'=>'7.4.16', 'laravel'=>'13.26.1'},
            'amphp_supported_in_fixture'=>!$shop, 'routes'=>[]];
        foreach ($routes as $route=>$label) {
            $results = [];
            foreach (MODE_NAMES as $key=>$name) {
                if ($shop && str_starts_with($key, 'amp')) {
                    continue;
                }
                $samples = $runs[$app][$route][$key];
                ksort($samples);
                if (array_keys($samples) !== [1,2,3]) {
                    throw new LogicException("Expected three runs for $app $route $key");
                }
                $rates = array_column($samples, 'rps');
                sort($rates, SORT_NUMERIC);
                $results[$key] = [
                    'label'=>$name, 'slots_per_worker'=>str_starts_with($key, 'amp') ? (int)substr($key, 3) : 1,
                    'median_rps'=>$rates[1], 'runs'=>array_values($samples),
                ];
            }
            $apps[$app]['routes'][$route] = ['label'=>$label, 'results'=>$results];
        }
    }
    return $report = [
        'date'=>'2026-12-16', 'version'=>'1.0.0-rc2', 'php'=>'8.5.13 ZTS', 'workers'=>4,
        'method'=>ORIGIN.'/benchmarks/modes#method', 'amphp'=>'experimental',
        'requests'=>$total, 'unit'=>'requests per second', 'statistic'=>'median of three runs',
        'lookup'=>'20 ms HTTP wait and a MariaDB indexed read before framework dispatch',
        'magento'=>'Magento 2.4.9 with emCube resident workers or the regular front controller. Full-page cache disabled. No AMPHP storefront runs.',
        'apps'=>$apps,
    ];
}

function modeTable(string $app): array
{
    $routes = modeReport()['apps'][$app]['routes'];
    $table = [['Mode', ...array_values(MODE_ROUTES[$app])]];
    foreach (reset($routes)['results'] as $key=>$result) {
        $row = [$result['label']];
        foreach ($routes as $route) {
            $row[] = modeRate($route['results'][$key]['median_rps']);
        }
        $table[] = $row;
    }
    return $table;
}
