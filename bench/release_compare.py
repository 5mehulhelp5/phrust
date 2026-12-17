"""Compare two Linux Phrust packages with optional FrankenPHP on disposable app copies.

See docs/benchmark-method.md for the workload. Run from the repository root.
python3 bench/release_compare.py --baseline /path/to/old/phrust --candidate /path/to/new/phrust \
    --fixtures apps --frankenphp bench/bin/frankenphp --out target/comparison
Use --check to verify settings, workers, responses and the load client without timed runs.
Use --seconds to change the length of each of the six measured samples per server and route.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
import csv
import hashlib
import http.client
from itertools import permutations
import json
import os
from pathlib import Path
import platform
import re
import shutil
import socket
from statistics import median
import subprocess
import tempfile
import time

HOST = "127.0.0.1"
ROUTES = {"symfony": "/whoami", "laravel": "/up"}
TICKS = os.sysconf("SC_CLK_TCK")
INI = """opcache.enable=1
opcache.enable_cli=1
opcache.validate_timestamps=0
opcache.file_update_protection=0
opcache.memory_consumption=256
opcache.max_accelerated_files=60000
opcache.jit=disable
opcache.jit_buffer_size=0
realpath_cache_size=10M
realpath_cache_ttl=7200
memory_limit=512M
display_errors=0
log_errors=1
session.save_path=/tmp
"""
# A separate worker process checks the runtime, keeping the timed worker code unchanged.
PROBE = """<?php
$loop = function_exists('phrust_handle_request') ? 'phrust_handle_request' : 'frankenphp_handle_request';
while ($loop(static function () {
    $extensions = get_loaded_extensions();
    sort($extensions);
    echo json_encode([
        'php' => PHP_VERSION, 'zts' => PHP_ZTS, 'extensions' => $extensions,
        'opcache' => opcache_get_status(false)['opcache_enabled'] ?? false,
        'jit' => opcache_get_status(false)['jit']['on'] ?? false,
        'ini' => array_map('ini_get', array_combine($keys = ['opcache.validate_timestamps',
            'opcache.jit_buffer_size', 'auto_globals_jit', 'implicit_flush', 'memory_limit'], $keys))
    ], JSON_THROW_ON_ERROR);
})) {}
"""


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def save(path, data):
    path.write_text(json.dumps(data, indent=2) + '\n')
    # Keep one row per completed timed load. Warmups stay in the JSON report.
    fields = ['app', 'route', 'server', 'position', 'sample', 'requests', 'seconds',
              'rps', 'p95_ms', 'pss_mib', 'ticks', 'cpu_us']
    with path.with_name('runs.csv').open('w', newline='') as stream:
        writer = csv.DictWriter(stream, fieldnames=fields, lineterminator='\n')
        writer.writeheader()
        for app, stats in data['apps'].items():
            for name, state in stats['servers'].items():
                for row in state['runs']:
                    order = data['orders'][row['sample'] - 1]
                    writer.writerow(dict(app=app, route=stats['path'], server=name,
                                         position=order.index(name) + 1, **row))


def prepare(args, work, app, env):
    src = args.fixtures / app
    dst = work / app
    # Cached paths from the original install must never be used on the copied tree.
    def ignore(path, files):
        relative = Path(path).relative_to(src)
        if str(relative) in ('bootstrap/cache', 'storage/framework/views',
                              'storage/framework/sessions', 'storage/logs'):
            return files
        return {'.git', 'node_modules', 'var'} if relative == Path('.') else set()

    shutil.copytree(src, dst, ignore=ignore)
    if app == 'symfony':
        with (dst / '.env').open('a') as dotenv:
            dotenv.write('\nAPP_ENV=prod\nAPP_DEBUG=0\n')
    commands = [['bin/console', 'cache:clear']] if app == 'symfony' else [
        ['artisan', 'config:cache'], ['artisan', 'view:cache']]
    for cmd in commands:
        subprocess.run([args.php, *cmd], check=True, cwd=dst, env=env)
    packages = json.loads((dst / 'composer.lock').read_text())['packages']
    name = 'symfony/framework-bundle' if app == 'symfony' else 'laravel/framework'
    return dict(framework=next(p['version'] for p in packages if p['name'] == name),
                composer_lock=digest(dst / 'composer.lock'), worker=digest(dst / 'public/phrust-worker.php'))


def fetch(port, path):
    conn = http.client.HTTPConnection(HOST, port, timeout=5)
    try:
        conn.request('GET', path, headers={'Host': 'localhost'})
        response = conn.getresponse()
        data = response.read()
        if response.status != 200:
            raise RuntimeError((port, path, response.status, data[:160]))
        return response.headers, data
    finally:
        conn.close()


@contextmanager
def serve(args, work, app, env, name, binary):
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = sock.getsockname()[1]
    public = work / app / 'public'
    worker = public / 'phrust-worker.php'
    if name == 'frankenphp':
        config = work / 'Caddyfile'
        config.write_text(f"""{{
    auto_https off
    admin off
    frankenphp {{
        num_threads 5
        worker {{
            file "{worker}"
            num 4
        }}
    }}
}}
:{port} {{
    bind {HOST}
    root "{public}"
    @dynamic not file
    rewrite @dynamic /phrust-worker.php
    php
}}
""")
        command = [binary, 'run', '--config', config]
    else:
        command = [binary, 'serve', '--listen', f'{HOST}:{port}', '--mode', 'worker',
                   '--in-process', '--children', '4', '--request-format', 'cgi',
                   '--docroot', public, '--worker', worker]
    log = args.out / f'{app}-{name}.log'
    with log.open('wb') as output:
        proc = subprocess.Popen(['taskset', '-c', args.server_cpus, *command],
                                env=dict(env, PHP_INI_SCAN_DIR=str(work / 'ini')),
                                stdout=output, stderr=subprocess.STDOUT)
        try:
            for _ in range(250):
                if proc.poll() is not None:
                    raise RuntimeError(log.read_text()[-800:])
                try:
                    with socket.create_connection((HOST, port), timeout=.2):
                        break
                except OSError:
                    time.sleep(.025)
            else:
                raise RuntimeError(f'{name} failed to bind')
            yield proc.pid, port
        finally:
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise


def verify(pid, port, app, state):
    previous = state['workers'].copy()
    with ThreadPoolExecutor(16) as pool:
        responses = list(pool.map(lambda _: fetch(port, ROUTES[app]), range(32)))
    for headers, body in responses:
        if app == 'symfony':
            assert body == f'area=WHOAMI user=anonymous roles=- session=- pid={pid}\n'.encode(), body[:150]
            normalized = body.replace(str(pid).encode(), b'PID')
        else:
            assert b'Application up' in body and b'HTTP request received' in body
            normalized, count = re.subn(rb'Response rendered in \d+ms\.', b'TIME', body)
            assert count == 1
        fingerprint = hashlib.sha256(normalized).hexdigest()
        assert state.setdefault('body', fingerprint) == fingerprint, (app, port, fingerprint)
        boot = headers['X-Phrust-Boot']
        number = int(headers['X-Phrust-Requests'])
        assert boot and number > previous.get(boot, 0), (boot, number)
        state['workers'][boot] = max(number, state['workers'].get(boot, 0))
    assert len(state['workers']) <= 4, state['workers']
    return len(body)


def ticks(pid):
    fields = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    return int(fields[11]) + int(fields[12])


def sample(args, app, name, runtime, state, label, seconds):
    pid, port = runtime
    size = verify(pid, port, app, state)
    cmd = ['taskset', '-c', args.client_cpus, args.oha, '--no-tui', '--output-format', 'json',
           '--http-version', '1.1', '--disable-compression', '-H', 'Host: localhost', '-c', '64',
           '-w', '-t', '10s', '-r', '0', *(['-n', '128'] if args.check else ['-z', f'{seconds}s']),
           f'http://{HOST}:{port}{ROUTES[app]}']
    before = ticks(pid)
    raw = subprocess.check_output(cmd, timeout=seconds + 15, env={'PATH': os.environ['PATH']})
    cpu = ticks(pid) - before
    rss = Path(f'/proc/{pid}/smaps_rollup').read_text()
    pss_kib = int(re.search(r'^Pss:\s+(\d+)', rss, re.M)[1])
    (args.out / f'{app}-{name}-{label}.json').write_bytes(raw)
    result = json.loads(raw)
    n = result['statusCodeDistribution'].get('200', 0)
    info = result['summary']
    assert n > 0 and result['statusCodeDistribution'] == {'200': n} and not result['errorDistribution'], result
    assert info['successRate'] == 1
    assert abs(info['totalData'] - n * size) <= n * (8 if app == 'laravel' else 0)
    verify(pid, port, app, state)
    assert len(state['workers']) == 4, state['workers']
    row = dict(sample=label, requests=n, seconds=info['total'], rps=n / info['total'],
               p95_ms=1000 * result['latencyPercentiles']['p95'], pss_mib=pss_kib / 1024,
               ticks=cpu, cpu_us=1e6*cpu / TICKS / n)
    print(app, name, label, f"{row['rps']:.1f} req/s" if not args.check else 'OK', flush=True)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', required=True, type=Path)
    parser.add_argument('--candidate', required=True, type=Path)
    parser.add_argument('--frankenphp', type=Path)
    parser.add_argument('--oha', type=Path, default=Path('bench/bin/oha'))
    parser.add_argument('--fixtures', type=Path, default=Path('apps'))
    parser.add_argument('--php', default='php')
    parser.add_argument('--server-cpus', default='0-7')
    parser.add_argument('--client-cpus', default='8-19')
    parser.add_argument('--seconds', type=int, default=10,
                        help='seconds per timed sample (default 10)')
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    if args.seconds <= 0:
        parser.error('--seconds must be a positive integer')
    args.out.mkdir(parents=True, exist_ok=False)
    binaries = {'baseline': args.baseline.resolve(), 'candidate': args.candidate.resolve()}
    if args.frankenphp:
        binaries['frankenphp'] = args.frankenphp.resolve()
    orders = list(permutations(binaries))
    orders *= 6 // len(orders)
    # Interleave opposite permutations so each server occupies every position twice.
    if len(binaries) == 3:
        orders = [orders[i] for i in (0, 5, 3, 1, 4, 2)]
    report = dict(checked_only=args.check, workers=4, connections=64, orders=orders,
                  seconds_per_run=args.seconds, benchmark_sha256=digest(Path(__file__)),
                  started_utc=time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()),
                  server_cpus=args.server_cpus, client_cpus=args.client_cpus,
                  ticks_per_second=TICKS, kernel=platform.release(), ini=INI,
                  cpu=re.search(r'model name\s+: (.+)', Path('/proc/cpuinfo').read_text())[1],
                  binaries={}, apps={})
    output = args.out / 'report.json'
    with tempfile.TemporaryDirectory(dir=args.out) as temp:
        work = Path(temp).resolve()
        (work / 'ini').mkdir()
        (work / 'ini/99-compare.ini').write_text(INI)
        probe = work / 'probe/public'
        probe.mkdir(parents=True)
        (probe / 'index.php').touch()
        (probe / 'phrust-worker.php').write_text(PROBE)
        env = dict(PATH=os.environ['PATH'], HOME=str(work), APP_DEBUG='0', RUST_LOG='warn')
        for name, binary in {**binaries, 'oha': args.oha}.items():
            flag = 'version' if name == 'frankenphp' else '--version'
            version = subprocess.check_output([binary, flag], text=True).strip()
            meta = report['binaries'][name] = dict(version=version, sha256=digest(binary))
            if name != 'oha':
                with serve(args, work, 'probe', env, name, binary) as (_, port):
                    meta.update(json.loads(fetch(port, '/probe')[1]))
                assert meta['zts'] and meta['opcache'] and not meta['jit']
                print(name, version, meta['php'], len(meta['extensions']), meta['ini'], flush=True)
        save(output, report)
        for app, path in ROUTES.items():
            env['APP_ENV'] = 'prod' if app == 'symfony' else 'production'
            stats = report['apps'][app] = prepare(args, work, app, env)
            stats.update(path=path, environment=env['APP_ENV'], servers={})
            with ExitStack() as stack:
                servers = {name: stack.enter_context(serve(args, work, app, env, name, binary))
                           for name, binary in binaries.items()}
                for name, runtime in servers.items():
                    state = stats['servers'][name] = dict(workers={}, warmups=[], runs=[])
                    for i in range(1, 6):
                        row = sample(args, app, name, runtime, state, f'warm{i}', 3)
                        warm = state['warmups']
                        warm.append(row)
                        if args.check or (i > 1 and abs(row['rps'] / warm[-2]['rps'] - 1) < .05):
                            break
                    save(output, report)
                assert len({state['body'] for state in stats['servers'].values()}) == 1
                if args.check:
                    continue
                for i, order in enumerate(orders, 1):
                    for name in order:
                        state = stats['servers'][name]
                        row = sample(args, app, name, servers[name], state, i, args.seconds)
                        state['runs'].append(row)
                        save(output, report)
                for name, state in stats['servers'].items():
                    state['median'] = {k: median(r[k] for r in state['runs'])
                                       for k in ('rps', 'p95_ms', 'pss_mib', 'cpu_us')}
                    print(app, name, state['median'], flush=True)
                save(output, report)


if __name__ == '__main__':
    main()
