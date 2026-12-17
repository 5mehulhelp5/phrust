"""Combine verified framework runs and private storefront samples, exporting metrics only."""
import argparse
import csv
import json
import sys
from itertools import product

FIELDS = 'run app route mode workers slots connections n seconds rps p95_ms http_200'.split()
BASE = [('request-cycle', 1), ('process', 1), ('zts', 1)]


def combine(frameworks, store):
    events = [json.loads(line) for line in store]
    checks = [(idx, event['full_page']) for idx, event in enumerate(events) if event['event'] == 'FPC']
    if events[-1]['event'] != 'passed' or [status for _, status in checks] != [0, 0]:
        raise ValueError('Missing successful storefront run or full_page checks')
    wanted = set()
    for app in ('magento', 'symfony', 'laravel'):
        shop = app == 'magento'
        routes = ('home', 'category', 'product') if shop else ('json', 'lookup')
        profiles = BASE if shop else BASE + [('amphp', slots) for slots in (1, 5, 20)]
        wanted.update(product([app], routes, profiles, [1, 2, 3]))
    rows = []
    for idx, event in enumerate(events):
        if event['event'] == 'sample':
            if not checks[0][0] < idx < checks[1][0]:
                raise ValueError('Storefront run outside cache checks')
            rows.append(dict(app='magento', workers=4, slots=1, connections=8, http_200=event['n'],
                             **{k: event[k] for k in ('run', 'route', 'mode', 'n', 'seconds', 'rps', 'p95_ms')}))
    if len(rows) != 27:
        raise ValueError('Expected 27 storefront samples')
    rows.extend(csv.DictReader(frameworks))
    for row in rows:
        app, route, mode = row['app'], row['route'], row['mode']
        for field in ('workers', 'connections', 'run', 'slots', 'n', 'http_200'):
            row[field] = int(row[field])
        for field in ('seconds', 'rps', 'p95_ms'):
            row[field] = float(row[field])
        wanted.remove((app, route, (mode, row['slots']), row['run']))
        if row['workers'] != 4 or row['connections'] != (8 if app == 'magento' else 96):
            raise ValueError('Unexpected worker or connection count')
        if not (row['n'] == row['http_200'] > 0 and row['p95_ms'] > 0 and row['seconds'] > 0
                and abs(row['rps'] - row['n'] / row['seconds']) < .02):
            raise ValueError('Check status, latency and throughput')
    if wanted:
        raise ValueError(f'Missing samples: {wanted}')
    return rows


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('frameworks', type=argparse.FileType('r'))
    parser.add_argument('store', type=argparse.FileType('r'))
    args = parser.parse_args()
    samples = combine(args.frameworks, args.store)
    writer = csv.DictWriter(sys.stdout, fieldnames=FIELDS, lineterminator='\n')
    writer.writeheader()
    writer.writerows(samples)
