"""Compare regular RC2 workers and the experimental RC2 AMPHP scheduler."""
import csv
import statistics
import sys
import time
from fixture import HttpService
from lab import serve, state
from bench import load

PROFILES = [(0, 1), (1, 1), (4, 1), (0, 4), (20, 1), (0, 20)]
PATHS = ('http', 'sql', 'combined', 'read')


def sample(path, slots, workers):
    parallel = max(slots, workers)
    with HttpService() as backend, serve(backend, slots, workers=workers, driver='amp') as (proc, port, stats):
        before = state(port)
        assert before['zts'] and before['opcache'] and not before['jit'], before
        load(proc.pid, port, path, '0.5s' if path == 'read' else max(32, 20 * parallel), warm=True)
        started = backend.requests
        metrics = load(proc.pid, port, path, '2s' if path == 'read' else 100 * parallel)
        after = state(port)
        if workers == 1:
            assert after['boot'] == before['boot']
        if path in ('http', 'combined'):
            assert backend.peak == parallel, backend.peak
            assert backend.requests == started + metrics['n'] + 2
        if slots:
            assert max(after['sql_open'], after['http_open']) <= slots
    return dict(**metrics, http_peak=backend.peak, active_peak=stats.get('peak', ''))


def main():
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    rows = []
    writer = None
    for run in range(3):
        offset = 2 * run
        for slots, workers in PROFILES[offset:] + PROFILES[:offset]:
            profile = f'rc2-amp-{slots}' if slots else f'rc2-native-{workers}'
            for path in PATHS:
                row = dict(run=run + 1, profile=profile, workload=path, **sample(path, slots, workers))
                if not writer:
                    writer = csv.DictWriter(sys.stdout, fieldnames=row.keys(), lineterminator='\n')
                    writer.writeheader()
                writer.writerow(row)
                sys.stdout.flush()
                rows.append(row)
                print(*row.values(), file=sys.stderr, flush=True)
                time.sleep(1)
    for profile in dict.fromkeys(r['profile'] for r in rows):
        for path in PATHS:
            group = [r for r in rows if r['profile'] == profile and r['workload'] == path]
            print(profile, path, *(statistics.median(r[k] for r in group)
                  for k in ('rps', 'p95_ms', 'cpu_us', 'pss_kib')), file=sys.stderr)


if __name__ == '__main__':
    main()
