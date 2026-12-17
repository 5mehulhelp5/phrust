<?php
declare(strict_types=1);

const PROJECTS = ['phrust'=>'Phrust', 'frankenphp'=>'FrankenPHP'];
const ACTIVITY = ['commits'=>'Commits', 'days'=>'Active days', 'merged'=>'Merged PRs', 'releases'=>'Releases'];
const WINDOWS = ['3m'=>3, '6m'=>6, '1y'=>12, '2y'=>24];

function activityReport(): array
{
    static $data;
    return $data ??= json_decode(file_get_contents(ROOT.'/data/activity.json'), true, flags: JSON_THROW_ON_ERROR);
}

// Whole UTC months followed by the current partial month. An empty month
// after the first commit is a zero. Months before it have no observation.
function activitySeries(array $report, string $range): array
{
    $end = new DateTimeImmutable($report['as_of']);
    $projects = $report['projects'];
    $start = $end->modify('first day of this month')->modify('-'.(WINDOWS[$range] ?? 24).' months')->format('Y-m-d');
    if ($range === 'shared') {
        $start = max($start, ...array_column($projects, 'first_commit'));
    }

    $months = [];
    $zero = array_fill_keys(array_keys(ACTIVITY), 0);
    $totals = array_fill_keys(array_keys(PROJECTS), $zero);
    $month = new DateTimeImmutable(substr($start, 0, 7).'-01 UTC');
    for (; $month <= $end; $month = $month->modify('+1 month')) {
        $key = $month->format('Y-m');
        foreach ($projects as $slug=>$project) {
            $months[$key][$slug] = $key < substr($project['first_commit'], 0, 7) ? null : $zero;
        }
    }
    foreach ($projects as $slug=>$project) {
        foreach ($project['daily'] as $metric=>$dates) {
            foreach ($dates as $date=>$count) {
                if ($date < $start || $date > $end->format('Y-m-d')) {
                    continue;
                }
                $key = substr($date, 0, 7);
                $months[$key][$slug][$metric] += $count;
                $totals[$slug][$metric] += $count;
                if ($metric === 'commits') {
                    ++$months[$key][$slug]['days'];
                    ++$totals[$slug]['days'];
                }
            }
        }
    }
    return compact('start', 'end', 'months', 'totals');
}

function activityGuide(): array
{
    $data = activityReport();
    $series = activitySeries($data, '2y');
    $rows = [['Repository', ...array_values(ACTIVITY), 'Stars', 'Forks']];
    foreach (PROJECTS as $slug=>$name) {
        $project = $data['projects'][$slug];
        $rows[] = [$name, ...array_values($series['totals'][$slug]), $project['stars'], $project['forks']];
    }
    return [
        'title'=>'GitHub activity',
        'lead'=>'Compare Phrust and FrankenPHP commits, active days, merged pull requests and releases over two years.',
        'sections'=>[
            'coverage'=>['Coverage',
                'The snapshot runs from '.$series['start'].' to '.$data['as_of'].'. Phrust’s first commit is dated '.$data['projects']['phrust']['first_commit'].'. Earlier months have no Phrust history.',
                ['Table', $rows]],
            'method'=>['How to read the data',
                'Each period includes complete calendar months plus the current month through the snapshot time. Shared history starts on the later first commit within the two-year window.',
                'We count commits reachable from each default branch by UTC committer date, including merges. An active day has at least one such commit. Pull requests count on their merge date across all branches. Releases include published GitHub prereleases. A version in the source tree may have no GitHub release.',
                'Stars, forks, open issues, open pull requests and language bytes describe the snapshot date. The daily JSON omits zero counts. Activity measures development frequency. For runtime performance, see the benchmarks.'],
        ],
        'links'=>['/activity.json'=>'Daily GitHub data', '/compare'=>'Worker comparison', '/benchmarks'=>'Runtime benchmarks',
            REPO=>'Phrust on GitHub', 'https://github.com/php/frankenphp'=>'FrankenPHP on GitHub'],
    ];
}
