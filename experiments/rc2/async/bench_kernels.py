"""Warm, stateless HTTP kernels, with driver selection from TOML only."""
import argparse
import csv
import json
import statistics
import sys
import time

from fixture import HttpService
from lab import serve, state
from bench import load

PROFILES = [(1, 0), (1, 4), (4, 0), (1, 20), (20, 0)]
MULTI = [(1, 20), (2, 10), (4, 5), (4, 20), (4, 0)]
FRAMEWORKS = ('symfony', 'laravel')
ROUTES = ('json', 'lookup')


def expected(name, route):
    return json.dumps(dict(framework=name, route=route), separators=(',', ':')).encode()


def application(backend, name, workers, slots):
    return serve(backend, slots, workers=workers, driver='amp', configured=True, framework=name+'-kernel')


def sample(name, route, workers, slots, connections=32):
    width = workers * max(slots, 1)
    with HttpService() as backend, application(backend, name, workers, slots) as (proc, port, summary):
        boot = state(port)
        assert boot['zts'] and boot['opcache'] and not boot['jit'], boot
        assert boot['framework'] == name and boot['slots'] == slots
        assert boot['session_api'] == (slots == 0) and boot['header_api'] == (slots == 0)
        content = expected(name, route)
        path = 'bench/' + route
        load(proc.pid, port, path, '0.6s' if route == 'json' else max(connections, 25 * width),
             warm=True, expected=content, connections=connections)
        started = backend.requests
        before = state(port)
        measured = load(proc.pid, port, path, '2s' if route == 'json' else 100 * width,
                        expected=content, connections=connections)
        after = state(port)
        if workers == 1:
            assert boot['boot'] == before['boot'] == after['boot']
            assert after['kernel_calls'] - before['kernel_calls'] == measured['n'] + 2
        if route == 'lookup':
            # At large widths some requests may already be processing the SQL
            # result while others are still waiting for HTTP. Report actual peak.
            assert 0 < backend.peak <= width, (name, width, backend.peak)
            if width <= 20:
                assert backend.peak == width, (name, width, backend.peak)
            assert backend.requests == started + measured['n'] + 2
        else:
            assert backend.requests == 0
    stats = summary.get('workers', [])
    if slots:
        assert all(w['served'] > 0 for w in stats), stats
    return dict(**measured, http_peak=backend.peak, active_peak=summary.get('peak', ''),
                connections=connections, workers_observed=len(stats) if slots else '',
                min_served=min((w['served'] for w in stats), default=''),
                max_served=max((w['served'] for w in stats), default=''))


def main():
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--multi', action='store_true', help='Compare 1, 2 and 4 workers with 96 clients')
    multi = parser.parse_args().multi
    profiles = MULTI if multi else PROFILES
    connections = 96 if multi else 32
    rows = []
    writer = None
    for run in range(3):
        offset = 2 * run
        for workers, slots in profiles[offset:] + profiles[:offset]:
            for name in (FRAMEWORKS if run % 2 == 0 else reversed(FRAMEWORKS)):
                for route in ROUTES:
                    metrics = sample(name, route, workers, slots, connections)
                    row = dict(run=run + 1, framework=name, route=route, workers=workers, slots=slots, **metrics)
                    if writer is None:
                        writer = csv.DictWriter(sys.stdout, fieldnames=row.keys(), lineterminator='\n')
                        writer.writeheader()
                    writer.writerow(row)
                    sys.stdout.flush()
                    rows.append(row)
                    print(*row.values(), file=sys.stderr, flush=True)
                    time.sleep(1)
    for name in FRAMEWORKS:
        for route in ROUTES:
            for workers, slots in profiles:
                group = [r for r in rows if (r['framework'], r['route'], r['workers'], r['slots'])
                         == (name, route, workers, slots)]
                assert len(group) == 3
                print(name, route, workers, slots, *(statistics.median(r[k] for r in group)
                      for k in ('rps', 'p95_ms', 'cpu_us', 'pss_kib')), file=sys.stderr)


if __name__ == '__main__':
    main()
