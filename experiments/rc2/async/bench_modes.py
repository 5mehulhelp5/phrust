"""Compare the same routes across request-cycle, worker and AMPHP configurations."""
import argparse
import csv
import hashlib
import json
import sys
import time
from concurrent.futures import ThreadPoolExecutor

from bench_kernels import FRAMEWORKS, ROUTES, expected
from fixture import HttpService
from lab import fetch, serve, state, token
from bench import load

PROFILES = [('request-cycle', 0), ('process', 0), ('zts', 0),
            ('zts', 1), ('zts', 5), ('zts', 20)]
WORKERS = 4
CONNECTIONS = 96


def mode_server(backend, name, mode, slots):
    return serve(backend, slots, workers=WORKERS, driver='amp', configured=True,
                 framework=name+'-kernel', lifecycle=mode)


def verify(port, framework, mode, slots):
    boot = state(port)
    assert boot['php'] == '8.5.13' and boot['zts'] and boot['opcache'] and not boot['jit'], boot
    assert boot['framework'] == framework and boot['slots'] == slots
    assert boot['header_api'] == boot['session_api'] == (not slots)
    for route in ROUTES:
        assert fetch(port, '/bench/'+route) == (200, expected(framework, route))

    def probe(i):
        label = f'probe-{i}'
        body = bytes(range(128)) + str(i).encode()
        code, data = fetch(port, f'/bench/lookup?value={i}', body, label)
        assert code == 200, (code, data[:160])
        result = json.loads(data)
        row = result['result']['row']
        assert result['framework'] == framework and result['route'] == 'lookup'
        assert result['label'] == label and result['value'] == str(i)
        assert result['hash'] == hashlib.sha256(body).hexdigest()
        assert row['marker'] == token(label, body)
        assert row['title'] == f"item-{int(row['marker'][:2], 16)}"
        return result['result']['boot']

    with ThreadPoolExecutor(12) as clients:
        boots = set(clients.map(probe, range(24)))
    if mode == 'request-cycle':
        assert len(boots) == 24 and boot['boot'] not in boots
    else:
        assert len(boots) <= WORKERS
    print(framework, mode, slots, 'verified 24 posts, boots', len(boots), file=sys.stderr)


def sample(backend, proc, port, name, route, slots):
    width = WORKERS * max(1, slots)
    opts = dict(expected=expected(name, route), connections=CONNECTIONS)
    path = 'bench/'+route
    load(proc.pid, port, path, '0.6s' if route == 'json' else max(CONNECTIONS, 25 * width),
         warm=True, **opts)
    start = backend.requests
    metrics = load(proc.pid, port, path, '3s' if route == 'json' else 125 * width, **opts)
    # "load" checks an additional full response before and after timing.
    assert backend.requests-start == (metrics['n']+2 if route == 'lookup' else 0)
    assert backend.peak <= width
    if route == 'lookup':
        assert backend.peak > 0
    # Master PID alone does not include CPU or memory in PHP child processes.
    return {k: metrics[k] for k in ('n', 'seconds', 'rps', 'p95_ms', 'http_200')}


def main():
    if not __debug__:
        raise SystemExit('Enable assertions')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='Only run functional checks')
    args = parser.parse_args()
    writer = None
    for rnd in range(1 if args.check else 3):
        offset = 2 * rnd
        for lifecycle, slots in PROFILES[offset:] + PROFILES[:offset]:
            mode = 'amphp' if slots else lifecycle
            for name in (FRAMEWORKS if rnd % 2 == 0 else reversed(FRAMEWORKS)):
                if args.check:
                    with HttpService() as backend, mode_server(backend, name, lifecycle, slots) as (_, port, _):
                        verify(port, name, lifecycle, slots)
                    continue
                for route in ROUTES:
                    with HttpService() as backend, mode_server(backend, name, lifecycle, slots) as (proc, port, summary):
                        boot = state(port)
                        assert boot['php'] == '8.5.13' and boot['opcache'] and not boot['jit'] and boot['zts']
                        assert boot['framework'] == name and boot['slots'] == slots
                        assert boot['header_api'] == boot['session_api'] == (not slots)
                        data = sample(backend, proc, port, name, route, slots)
                    if slots:
                        assert len(summary['workers']) == WORKERS
                        assert all(0 < worker['peak'] <= slots for worker in summary['workers'])
                    row = dict(run=rnd+1, app=name, route=route, mode=mode, workers=WORKERS,
                               slots=max(1, slots), connections=CONNECTIONS, **data)
                    if not writer:
                        writer = csv.DictWriter(sys.stdout, fieldnames=row.keys(), lineterminator='\n')
                        writer.writeheader()
                    writer.writerow(row)
                    sys.stdout.flush()
                    print(*row.values(), file=sys.stderr, flush=True)
                    time.sleep(.65)


if __name__ == '__main__':
    main()
