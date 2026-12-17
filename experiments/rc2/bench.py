"""One PHP interpreter per run, same handler, HTTP client and delayed TCP service."""
import argparse
import csv
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time
from lab import Backend, CPU, HELLO, HOST, ROOT, fetch, serve, state

WORK = {'io': 120, 'blocking': 120, 'cpu': 40000, 'json': 400000}
HZ = os.sysconf('SC_CLK_TCK')


def ticks(pid):
    fields = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    return int(fields[11]) + int(fields[12])


def pss(pid):
    lines = Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines()
    return int(next(line for line in lines if line.startswith('Pss:')).split()[1])


def load(pid, port, path, count, warm=False, *, expected=None, connections=32):
    # Timed runs drain in-flight responses. Fixed counts avoid bias on long waits.
    limit = ['-z', count, '-w'] if isinstance(count, str) else ['-n', str(count)]
    args = [ROOT / 'bench/bin/oha', *limit, '-c', str(connections), '-t', '8s', '-r', '0',
            '--no-tui', '--output-format', 'json', '--disable-compression',
            '--http-version', '1.1', f'http://{HOST}:{port}/{path}']
    if os.getenv('CLIENT_CPUS'):
        args = ['taskset', '-c', os.environ['CLIENT_CPUS'], *args]
    if expected is None:
        expected = CPU if path == 'cpu' else HELLO
    assert fetch(port, '/' + path) == (200, expected)
    before = ticks(pid)
    with subprocess.Popen(args, stdout=subprocess.PIPE) as client:
        try:
            if not warm:
                time.sleep(.8)
                assert client.poll() is None, 'Increase sample size'
                sample = pss(pid)
            data = client.communicate(timeout=30)[0]
        finally:
            if client.poll() is None:
                client.kill()
                client.wait()
    elapsed_ticks = ticks(pid) - before
    assert client.returncode == 0
    result = json.loads(data)
    summary = result['summary']
    assert not result['errorDistribution'], result['errorDistribution']
    if isinstance(count, str):
        count = result['statusCodeDistribution'].get('200', 0)
        assert count > 0
    assert result['statusCodeDistribution'] == {'200': count}, result['statusCodeDistribution']
    assert summary['successRate'] == 1 and summary['totalData'] == len(expected) * count, summary
    assert fetch(port, '/' + path) == (200, expected)
    if not warm:
        return dict(n=count, seconds=round(summary['total'], 6),
                    rps=round(count / summary['total'], 2),
                    p95_ms=round(result['latencyPercentiles']['p95'] * 1000, 4),
                    cpu_us=round(1e6 * elapsed_ticks / HZ / count, 3),
                    pss_kib=sample, http_200=count)


def main():
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--scale-out', action='store_true',
                        help='Measure the same waits with 4 and 20 native PHP workers')
    scale_out = parser.parse_args().scale_out
    profiles = [(0, 4), (0, 20)] if scale_out else [(0, 1), (1, 1), (4, 1), (20, 1)]
    paths = ['io', 'blocking'] if scale_out else list(WORK)
    rows = []
    writer = None
    for run in range(3):
        offset = run % len(profiles)
        for slots, workers in profiles[offset:] + profiles[:offset]:
            profile = f'fiber-{slots}' if slots else 'rc2-native'
            if scale_out:
                profile += f'-{workers}'
            for path in paths:
                n = WORK[path] * (max(slots, workers) if path == 'io' else workers)
                with Backend() as backend, serve(backend, slots, workers=workers) as (proc, port, _):
                    boot = state(port)
                    assert boot['zts'] and boot['opcache'] and not boot['jit'], boot
                    load(proc.pid, port, path, max(32, n // 5), warm=True)
                    sample = load(proc.pid, port, path, n)
                    if workers == 1:
                        assert state(port)['boot'] == boot['boot']
                if path == 'io':
                    assert backend.peak == max(workers, slots), backend.peak
                row = dict(run=run + 1, profile=profile, workload=path, **sample,
                           backend_peak=backend.peak)
                if writer is None:
                    writer = csv.DictWriter(sys.stdout, fieldnames=row.keys(), lineterminator='\n')
                    writer.writeheader()
                writer.writerow(row)
                sys.stdout.flush()
                rows.append(row)
                print(*row.values(), file=sys.stderr, flush=True)
                time.sleep(1)
    for profile in dict.fromkeys(r['profile'] for r in rows):
        for path in paths:
            group = [r for r in rows if r['profile'] == profile and r['workload'] == path]
            print(profile, path, *(statistics.median(r[k] for r in group)
                  for k in ('rps', 'p95_ms', 'cpu_us', 'pss_kib')), file=sys.stderr)


if __name__ == '__main__':
    main()
