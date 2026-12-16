"""Local ZTS worker microbenchmarks. See docs/native-request.md for the CPU layout."""
from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
import re
from pathlib import Path
from statistics import median
import socket
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path("tests").resolve()))
import in_process as http  # noqa: E402

OUT = Path(os.getenv("OUTPUT", "target/native-bench"))
CLIENT = os.getenv("CLIENT", "8-19")
SECONDS = int(os.getenv("SECONDS_PER_RUN", "4"))
ROUNDS = int(os.getenv("ROUNDS", "5"))
COOLDOWN = float(os.getenv("COOLDOWN", "0"))
LOAD = os.getenv("OHA", "bench/bin/oha")
FRAMEWORKS = os.getenv("FRAMEWORKS")
KINETIS = Path(os.environ["KINETIS"]).resolve() if os.getenv("KINETIS") else None
BASE = None if KINETIS else Path(os.environ["BASELINE"]).resolve()
CANDIDATE = http.BINARY
FRANKEN = os.getenv("FRANKENPHP")
LABEL = "trace-123"
BODY = '{"sku":"example","quantity":2}'
INI = "opcache.enable=1\nopcache.validate_timestamps=0\nopcache.jit_buffer_size=0\n"
TICKS = os.sysconf('SC_CLK_TCK')
if KINETIS:
    INI += "enable_post_data_reading=0\n"
    os.environ["APP_ENV"] = "production"


def workload(name, mode):
    native = mode == "native"
    if FRAMEWORKS:
        return None, '/whoami' if name == 'symfony' else '/up', None, None
    if KINETIS:
        root = str(KINETIS).replace("\\", "\\\\").replace("'", "\\'")
        if mode == "franken":
            source = (f"<?php require '{root}/vendor/autoload.php'; "
                      f"Kinetis\\Runtime\\HttpStartup::assemble('{root}')->serve();")
        else:
            source = f"<?php $mode = '{mode}'; require '{root}/worker.php';"
        expected = b'Hello, World!' if name == 'plaintext' else b'{"message":"Hello, World!"}'
        return source, '/' + name, None, expected
    function = {"native": "phrust_handle_native_request",
                "franken": "frankenphp_handle_request"}.get(mode, "phrust_handle_request")
    param = r"Phrust\Request $r" if native else ""
    if name == 'echo':
        code = "echo 'ok';"
        path, body, expected = '/', None, b'ok'
    else:
        path = '/items?limit=3'
        body = BODY if name == 'post' else None
        values = (r"$r->method(), $r->path(), $r->queryString(), $r->header('X-Label')" if native else
                  r"$_SERVER['REQUEST_METHOD'], explode('?', $_SERVER['REQUEST_URI'], 2)[0], $_SERVER['QUERY_STRING'], $_SERVER['HTTP_X_LABEL']")
        result = ['POST' if body else 'GET', '/items', 'limit=3', LABEL]
        if body:
            data = "$r->body()" if native else "file_get_contents('php://input')"
            values += f", json_decode({data}, true)"
            result.append(json.loads(body))
        code = f"header('Content-Type: application/json'); echo json_encode([{values}], JSON_UNESCAPED_SLASHES);"
        expected = json.dumps(result, separators=(',', ':')).encode()
    return f"<?php\n$h = static function ({param}) {{ {code} }};\nwhile ({function}($h)) {{}}\n", path, body, expected


@contextmanager
def franken(source, public=None):
    # Optional reference only. Record the bundled PHP version with every run.
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        port, _ = http.ports()
        if public is None:
            (root / 'index.php').write_text(source)
        script = 'phrust-worker.php' if public else 'index.php'
        (root / 'bench.ini').write_text(INI)
        config = root / 'Caddyfile'
        config.write_text(f"""{{
    auto_https off
    admin off
    frankenphp {{
        num_threads 5
        worker {{
            file {public or root}/{script}
            num 4
        }}
    }}
}}
:{port} {{
    bind {http.HOST}
    root {public or root}
    rewrite * /{script}
    php
}}
""")
        env = dict(os.environ, HOME=tmp, PHP_INI_SCAN_DIR=tmp)
        with subprocess.Popen([FRANKEN, "run", "--config", config], env=env) as proc:
            try:
                for _ in range(250):
                    assert proc.poll() is None
                    try:
                        # Wait for the listener without making a different application request.
                        with socket.create_connection((http.HOST, port), timeout=.2):
                            break
                    except OSError:
                        time.sleep(.02)
                else:
                    raise RuntimeError("FrankenPHP failed to start")
                time.sleep(.25)  # Caddy binds before its PHP workers start.
                yield proc, port
            finally:
                proc.terminate()
                try:
                    proc.wait(5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise


@contextmanager
def amphp(jit):
    port, _ = http.ports()
    env = dict(os.environ, APP_HOST=http.HOST, APP_PORT=str(port), APP_CORES="4",
               APP_MAX_CONNECTIONS="128")
    cmd = ["php", "-dopcache.enable_cli=1", "-dopcache.validate_timestamps=0",
           "-dopcache.jit=tracing", "-dopcache.jit_buffer_size=" + ("64M" if jit else "0")]
    probe = 'echo (int) (opcache_get_status(false)["jit"]["on"] ?? false);'
    actual = subprocess.check_output(cmd + ["-r", probe], cwd=KINETIS, env=env)
    if actual != (b"1" if jit else b"0"):
        raise RuntimeError("The PHP CLI did not apply the requested JIT setting")
    with subprocess.Popen(cmd + ["vendor/bin/kinetis-amphp"], cwd=KINETIS, env=env) as proc:
        try:
            for _ in range(250):
                assert proc.poll() is None
                try:
                    if http.fetch(port, "/__kinetis/health")[0] == 204:
                        break
                except OSError:
                    pass
                time.sleep(.02)
            else:
                raise RuntimeError("AMPHP workers failed to start")
            yield proc, port
        finally:
            proc.terminate()
            try:
                proc.wait(8)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise


def workers(pid, mode):
    if not mode.startswith("amphp"):
        return [pid]
    children = Path(f"/proc/{pid}/task/{pid}/children").read_text().split()
    assert len(children) == 4, children
    return [pid] + sorted(map(int, children))


def cpu(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])  # process utime + stime, including threads


def sample(name, mode, server, iteration):
    if COOLDOWN:
        time.sleep(COOLDOWN)
    proc, port = server
    _, path, body, expected = workload(name, mode)
    headers = {"X-Label": LABEL} if name != "echo" and not FRAMEWORKS else {}
    if body:
        headers['Content-Type'] = 'application/json'

    def verify():
        result = http.fetch(port, path, body, headers)
        if FRAMEWORKS:
            code, payload, _ = result
            assert code == 200, (name, mode, code, payload[:100])
            if name == 'symfony':
                assert re.fullmatch(rb'area=WHOAMI user=anonymous roles=- session=- pid=\d+\n', payload), payload[:100]
            else:
                assert b'Application up' in payload and b'HTTP request received' in payload, payload[:100]
            return len(payload)
        assert result[:2] == (200, expected), (name, mode, result[:2], expected)
        return len(expected)

    size = verify()
    cmd = ["taskset", "-c", CLIENT, LOAD, "--no-tui", "--output-format", "json",
           "-z", f"{SECONDS if iteration else 2}s", "-w", "-c", "64", "-t", "8s", "-r", "0",
           "--disable-compression", "--http-version", "1.1"]
    for key, value in headers.items():
        cmd.extend(["-H", key + ": " + value])
    if body:
        cmd.extend(["-m", "POST", "-d", body])
    pids = workers(proc.pid, mode)
    before = sum(map(cpu, pids))
    data = subprocess.check_output(cmd + [f"http://{http.HOST}:{port}{path}"], timeout=SECONDS + 15)
    ticks = sum(map(cpu, pids)) - before
    assert pids == workers(proc.pid, mode)
    verify()
    (OUT / f'{name}-{mode}-{iteration}.json').write_bytes(data)
    result = json.loads(data)
    n = result["statusCodeDistribution"]["200"]
    assert n > 0 and result["statusCodeDistribution"] == {'200': n} and not result["errorDistribution"]
    summary = result["summary"]
    assert summary["successRate"] == 1
    # Laravel includes render time in the HTML and Symfony includes a worker PID.
    tolerance = 10 if FRAMEWORKS else 0
    assert abs(summary["totalData"] - n * size) <= n * tolerance
    return dict(name=name, mode=mode, round=iteration, n=n, rps=n/summary["total"],
                p95_ms=result["latencyPercentiles"]["p95"]*1000,
                ticks=ticks, cpu_us=1e6*ticks/TICKS/n)


def main():
    if not __debug__ or ROUNDS < 1 or SECONDS < 1 or COOLDOWN < 0:
        raise SystemExit('Enable assertions and use positive durations')
    if FRAMEWORKS and KINETIS:
        raise SystemExit('Choose either FRAMEWORKS or KINETIS')
    OUT.mkdir(parents=True, exist_ok=False)
    modes = ['standard', 'native', 'amphp'] if KINETIS else ['baseline', 'standard', 'native']
    if FRANKEN:
        modes.append('franken')
    if KINETIS and os.getenv('AMP_JIT'):
        modes.append('amphp-jit')
    if KINETIS and os.getenv('KINETIS_CONTROL'):
        modes = ['standard', 'cgi-lite', 'native'] + (['franken-lite'] if FRANKEN else [])
    workloads = ['plaintext', 'json'] if KINETIS else ['echo', 'json', 'post']
    if FRAMEWORKS:
        workloads = ['symfony', 'laravel']
    meta = dict(modes=modes, affinity=sorted(os.sched_getaffinity(0)), client=CLIENT, ticks=TICKS, seconds=SECONDS,
                rounds=ROUNDS, cooldown=COOLDOWN, tokio=os.getenv('TOKIO_WORKER_THREADS', 'default'),
                hashes={str(p): hashlib.sha256(Path(p).read_bytes()).hexdigest()
                        for p in [BASE, CANDIDATE, LOAD, FRANKEN] if p})
    if KINETIS:
        meta['cli'] = subprocess.check_output(['php', '-v'], text=True).strip()
        meta['dependencies'] = hashlib.sha256((KINETIS / "composer.lock").read_bytes()).hexdigest()
    if FRAMEWORKS:
        meta['apps'] = {app: hashlib.sha256(Path(f'apps/{app}/composer.lock').read_bytes()).hexdigest()
                        for app in workloads}
    if FRANKEN:
        meta['franken'] = subprocess.check_output([FRANKEN, 'version'], text=True).strip()
    (OUT/'config.json').write_text(json.dumps(meta, indent=2))
    print(meta, flush=True)
    rows = []
    for name in os.getenv('WORKLOADS', ' '.join(workloads)).split():
        assert name in workloads
        public = None
        if FRAMEWORKS:
            public = Path(f'apps/{name}/public').resolve()
            os.environ.update(APP_ENV='prod' if name == 'symfony' else 'production', APP_DEBUG='0')
        with ExitStack() as stack:
            servers = {}
            for mode in modes:
                source, *_ = workload(name, mode)
                if mode.startswith('franken'):
                    servers[mode] = stack.enter_context(franken(source, public))
                elif mode.startswith('amphp'):
                    servers[mode] = stack.enter_context(amphp(mode == 'amphp-jit'))
                else:
                    http.BINARY = BASE if mode == 'baseline' else CANDIDATE
                    extra = 'request_format="native"' if FRAMEWORKS and mode == 'native' else ''
                    servers[mode] = stack.enter_context(
                        http.server(4, source=source or '', ini=INI, extra=extra, public=public)
                    )[:2]
                sample(name, mode, servers[mode], 0)
            for i in range(ROUNDS):
                offset = i % len(modes)
                for mode in modes[offset:] + modes[:offset]:
                    row = sample(name, mode, servers[mode], i+1)
                    rows.append(row)
                    (OUT/'runs.json').write_text(json.dumps(rows, indent=2))
                    print(name, i+1, mode, round(row['rps']), round(row['cpu_us'], 2), flush=True)
            for mode in modes:
                samples = [r for r in rows if r['name'] == name and r['mode'] == mode]
                print('median', name, mode, {k: round(median(x[k] for x in samples), 3)
                      for k in ('rps', 'cpu_us', 'p95_ms')}, flush=True)


if __name__ == '__main__':
    main()
