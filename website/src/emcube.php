<?php
declare(strict_types=1);

function emcubeReport(): array
{
    static $data;
    return $data ??= json_decode(file_get_contents(ROOT.'/data/emcube.json'), true, flags: JSON_THROW_ON_ERROR);
}

// Cache the two storefront traces only in workers that serve the interactive report.
// Memory, descriptors and recycles cover each server's entire process tree.
function emcubeTraces(): array
{
    static $traces;
    if (isset($traces)) {
        return $traces;
    }
    $file = fopen(ROOT.'/data/emcube.csv', 'r');
    $fields = fgetcsv($file, escape:'');
    $previous = [];
    $series = [];
    while (($row = fgetcsv($file, escape:'')) !== false) {
        $sample = array_combine($fields, $row);
        $mode = $sample['scope'];
        if (!in_array($mode, ['zts', 'pool'], true)) {
            continue;
        }
        [$time, $count] = $previous[$mode] ?? [0, 0];
        $series['rps'][$mode][] = round(($sample['scope_requests'] - $count) / ($sample['s'] - $time), 2);
        $previous[$mode] = [$sample['s'], $sample['scope_requests']];
        foreach (['anon', 'pss'] as $key) {
            $series[$key][$mode][] = round($sample[$key.'_kib'] / 1024, 2);
        }
        foreach (['p50', 'p95', 'p99'] as $key) {
            $series[$key][$mode][] = (int)$sample['interval_'.$key.'_ms'];
        }
        foreach (['recycles', 'fds'] as $key) {
            $series[$key][$mode][] = (int)$sample[$key];
        }
    }
    fclose($file);
    return $traces = $series;
}
