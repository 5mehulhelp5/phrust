"""Black-box checks for a ZTS build. See docs/development.md."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

BINARY = Path(sys.argv[1] if len(sys.argv) > 1 else "target/zts/release/phrust").resolve()
HOST = "127.0.0.1"

WORKER = r"""<?php
$boot = bin2hex(random_bytes(6));
$count = 0;
while (phrust_handle_request(static function () use ($boot, &$count) {
    ++$count;
    if (isset($_GET['fatal'])) {
        throw new RuntimeException("intentional failure");
    }
    if (isset($_GET['spin'])) {
        touch(__DIR__ . '/started');
        while (true) {}
    }
    if (isset($_GET['pause'])) {
        touch(__DIR__ . '/started');
        usleep(1500000);
        touch(__DIR__ . '/completed');
    }
    if (isset($_GET['barrier'])) {
        touch(__DIR__ . '/joined-' . $boot);
        $until = microtime(true) + 3;
        while (count(glob(__DIR__ . '/joined-*')) < 4) {
            if (microtime(true) > $until) {
                throw new RuntimeException("workers never ran concurrently");
            }
            usleep(1000);
        }
    }
    header('X-Worker: ' . $boot);
    echo json_encode([
        getmypid(), PHP_ZTS, $boot, $count, $_GET['id'] ?? null,
        $_COOKIE['value'] ?? null, $_SERVER['HTTP_X_LABEL'] ?? null,
        hash('sha256', file_get_contents('php://input')),
    ]);
})) {}
"""


def ports():
    with socket.socket() as a, socket.socket() as b:
        a.bind((HOST, 0))
        b.bind((HOST, 0))
        return a.getsockname()[1], b.getsockname()[1]


def fetch(port, path, body=None, headers=None, *, method=None):
    connection = http.client.HTTPConnection(HOST, port, timeout=6)
    try:
        connection.request(method or ("POST" if body is not None else "GET"), path, body, headers or {})
        response = connection.getresponse()
        return response.status, response.read(), response.getheader("X-Worker")
    finally:
        connection.close()


@contextmanager
def server(children=4, limit=0, deadline=5, source=WORKER, *, ini="", extra="", in_process=True,
           stderr=None, args=(), public=None):
    port, status = ports()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        script = root / "index.php"
        script.write_text(source)
        if public is not None:
            script = public / "phrust-worker.php"
            assert script.is_file(), script
        (root / "style.css").write_text("body {}")
        config = root / "phrust.toml"
        config.write_text(f"""
[server]
listen = "{HOST}:{port}"
status_listen = "{HOST}:{status}"
request_timeout = {deadline}
[php]
docroot = "{public or root}"
worker = "{script}"
ini = '''{ini}'''
[pool]
mode = "worker"
in_process = {str(in_process).lower()}
children = {children}
requests_per_child = {limit}
{extra}
""")
        proc = subprocess.Popen([BINARY, "serve", "--config", config, *args],
                                env=dict(os.environ, TMPDIR=directory), stderr=stderr)
        try:
            for _ in range(250):
                assert proc.poll() is None, proc.returncode
                try:
                    metrics = fetch(status, "/metrics")[1].decode().splitlines()
                    if f"phrust_pool_live {children}" in metrics:
                        break
                except OSError:
                    pass
                time.sleep(.02)
            else:
                raise RuntimeError("pool never became ready")
            if in_process:
                assert not list(root.glob("*.sock"))
            assert fetch(status, "/ready")[0] == 200
            yield proc, port, status, root
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                assert proc.wait(8) == 0
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise


def startup_failure():
    with tempfile.TemporaryDirectory() as directory:
        script = Path(directory) / "early.php"
        script.write_text("<?php return;")
        port, _ = ports()
        result = subprocess.run(
            [BINARY, "serve", "--listen", f"{HOST}:{port}", "--mode", "worker",
             "--children", "1", "--handler", script, "--worker", script, "--in-process"],
            capture_output=True, timeout=5,
        )
        assert result.returncode == 1, result
        assert b"without entering the request loop" in result.stderr, result.stderr


def parallel():
    with server() as (proc, port, _, _):
        assert fetch(port, "/style.css")[:2] == (200, b"body {}")

        def client(i):
            label = str(i)
            data = (label.encode() + b"\x00\xff") * (i + 1)
            rich = i % 2 == 0
            headers = {"Content-Type": "application/octet-stream"}
            if rich:
                headers.update({"Cookie": "value=" + label, "X-Label": label})
            path = "/?id=" + label + ("&barrier=1" if i < 4 else "")
            code, body, boot = fetch(port, path, data, headers)
            assert code == 200, (code, body[:100])
            pid, zts, identifier, count, query, cookie, header, digest = json.loads(body)
            assert pid == proc.pid and zts and identifier == boot and count >= 1
            assert query == label and digest == hashlib.sha256(data).hexdigest()
            assert cookie == header == (label if rich else None)
            return identifier, count

        with ThreadPoolExecutor(max_workers=4) as pool:
            first = list(pool.map(client, range(4)))
        assert len({key for key, _ in first}) == 4
        with ThreadPoolExecutor(max_workers=64) as pool:
            rest = list(pool.map(client, range(4, 516)))
        assert len(set(first + rest)) == 516
        assert {k for k, _ in first} == {k for k, _ in rest}


def recycling():
    with server(1, limit=2) as (proc, port, _, _):
        records = [json.loads(fetch(port, "/")[1]) for _ in range(12)]
        assert all(r[0] == proc.pid for r in records)
        assert [r[3] for r in records] == [1, 2] * 6
        assert len({r[2] for r in records}) == 6
        assert fetch(port, "/?fatal")[0] == 500
        assert json.loads(fetch(port, "/")[1])[3] == 1


def queued_recycling():
    # Keep a backlog while the only interpreter repeatedly recycles.
    # A new script must be able to pick up pending work from its predecessor.
    with server(1, limit=3) as (_, port, _, _):
        def client(i):
            data = (str(i).encode() + b"\0\xff") * 4096
            label = str(i)
            code, body, boot = fetch(port, "/?id=" + label, data,
                                     {"X-Label": label, "Content-Type": "application/octet-stream"})
            assert code == 200, (code, body[:100])
            record = json.loads(body)
            assert record[2] == boot and record[4] == record[6] == label
            assert record[7] == hashlib.sha256(data).hexdigest()
            return boot, record[3]

        with ThreadPoolExecutor(max_workers=16) as pool:
            records = list(pool.map(client, range(60)))
        assert len(set(records)) == 60
        assert len({key for key, _ in records}) == 20
        assert {n for _, n in records} == {1, 2, 3}


def persistent_resources():
    # A persistent connection must close at retirement, before thread detach.
    # Count the actual database handles, independent of allocator caching.
    source = r"""<?php
$boot = bin2hex(random_bytes(6));
$db = new PDO('sqlite:'.__DIR__.'/worker.sqlite', null, null, [PDO::ATTR_PERSISTENT => true]);
while (phrust_handle_request(static function () use ($db, $boot) {
    header('X-Worker: ' . $boot);
    echo $db->query('SELECT 1')->fetchColumn();
})) {}
"""
    with server(1, limit=2, source=source) as (proc, port, _, root):
        boots = []
        for _ in range(25):
            code, text, boot = fetch(port, "/")
            assert (code, text) == (200, b"1")
            boots.append(boot)
        assert len(set(boots)) == 13
        # The last worker has served only one request and is still alive.
        handles = Path(f"/proc/{proc.pid}/fd").glob("*")
        opened = sum(link.resolve() == root / "worker.sqlite" for link in handles)
        assert opened == 1, f"{opened} database handles left after 12 recycles"


def request_stream_lifetime():
    # Keep wrapper references across requests, alongside application state.
    source = r"""<?php
$cache = fopen('php://temp', 'w+');
fwrite($cache, 'worker cache');
$previous = [];
while (phrust_handle_request(static function () use ($cache, &$previous) {
    $old = array_map('is_resource', $previous);
    $previous = [fopen('php://input', 'r'), fopen('php://input', 'r')];
    $input = stream_get_contents($previous[0]);
    rewind($cache);
    echo json_encode([$old, stream_get_contents($cache), hash('sha256', $input)]);
})) {}
"""
    with server(1, source=source) as (_, port, _, _):
        for i, size in enumerate((16, 256 * 1024, 0, 32)):
            data = bytes([i]) * size
            code, body, _ = fetch(port, "/", data, {"Content-Type": "application/octet-stream"})
            assert code == 200
            assert json.loads(body) == [([False, False] if i else []), "worker cache",
                                        hashlib.sha256(data).hexdigest()]


def live_worker_memory():
    # Keep one interpreter alive, including during the final empty requests.
    source = r"""<?php
$boot = bin2hex(random_bytes(6));
while (phrust_handle_request(static function () use ($boot) {
    $data = file_get_contents('php://input');
    header('X-Worker: ' . $boot);
    echo json_encode([memory_get_usage(), count(get_resources()), strlen($data),
        $_COOKIE['test'] ?? null, $_GET['i'] ?? null, $_SERVER['HTTP_X_LABEL'] ?? null]);
})) {}
"""
    with server(1, limit=0, source=source) as (_, port, _, _):
        snapshots, boots = {}, set()
        conn = http.client.HTTPConnection(HOST, port, timeout=5)
        try:
            for i in range(2200):
                rich = 100 <= i < 2100
                label = str(i)
                if rich:
                    conn.request("POST", "/?i=" + label, b"abcd" * 1024, {
                        "Cookie": "test=" + label, "X-Label": label,
                        "Content-Type": "application/octet-stream"})
                else:
                    conn.request("GET", "/")
                response = conn.getresponse()
                boots.add(response.getheader("X-Worker"))
                assert response.status == 200
                heap, resources, *fields = json.loads(response.read())
                assert fields == ([4096, label, label, label] if rich else [0, None, None, None])
                if i in (99, 199, 2099, 2199):
                    snapshots[i] = heap, resources
        finally:
            conn.close()
        assert len(boots) == 1 and None not in boots
        for start, end in ((99, 2199), (199, 2099)):
            assert snapshots[end][0] - snapshots[start][0] < 65536, snapshots
            assert snapshots[end][1] == snapshots[start][1], snapshots


def frequent_recycling():
    # Amplify even a few hundred retained bytes per restart. Keep one HTTP
    # connection so socket churn does not dominate the memory measurement.
    source = """<?php
    $n = 0;
    while (phrust_handle_request(static function () use (&$n) {
        echo ++$n, '-', ini_get('precision');
        ini_set('precision', '18');
    })) {}
    """
    with server(1, limit=1, source=source, ini="precision=10") as (proc, port, _, _):
        snapshots = []
        conn = http.client.HTTPConnection(HOST, port, timeout=5)
        try:
            for i in range(12001):
                conn.request("GET", "/")
                response = conn.getresponse()
                assert response.status == 200 and response.read() == b"1-10"
                if i in (2000, 12000):
                    rollup = Path(f"/proc/{proc.pid}/smaps_rollup").read_text()
                    snapshots.append(int(next(row.split()[1] for row in rollup.splitlines()
                                              if row.startswith("Pss_Anon:"))))
        finally:
            conn.close()
        assert snapshots[1] - snapshots[0] < 2048, snapshots


def memory_recycling():
    code = WORKER.replace("++$count;", """++$count;
        static $retained;
        if (isset($_GET['grow'])) $retained = str_repeat('x', 4 * 1024 * 1024);
    """)
    for local in (True, False):
        with server(1, source=code, extra="recycle_memory_mib=3", in_process=local) as (_, port, _, _):
            first = fetch(port, "/")[2]
            assert first and fetch(port, "/")[2] == first
            status, _, boot = fetch(port, "/?grow")
            assert status == 200 and boot == first
            second = fetch(port, "/")[2]
            assert second and second != first


def deadline_after_disconnect():
    with server(1, deadline=1) as (_, port, _, root):
        initial = fetch(port, "/")[2]
        conn = http.client.HTTPConnection(HOST, port, timeout=5)
        conn.request("GET", "/?spin")
        for _ in range(100):
            if (root / "started").exists():
                break
            time.sleep(.005)
        conn.close()
        assert (root / "started").exists()
        code, _, boot = fetch(port, "/")
        assert code == 200 and boot and boot != initial

    # A healthy sibling can keep taking work while one thread is overdue.
    with server(2, deadline=1) as (_, port, status, _):
        assert fetch(port, "/?pause")[0] == 504
        assert fetch(status, "/ready")[0] == 200
        assert fetch(port, "/")[0] == 200
        time.sleep(.55)


def head_then_get():
    with server(1) as (_, port, _, _):
        status, body, boot = fetch(port, "/", method="HEAD")
        assert status == 200 and not body and boot
        status, body, next_boot = fetch(port, "/")
        assert status == 200 and next_boot == boot and json.loads(body)[3] == 2, body


def worker_execution_timer(in_process=True):
    # PHP's timer can count wall time on Linux ZTS. An expired idle timer
    # can log a fatal on SIGTERM even when the process exits with status 0.
    source = r"""<?php
$boot = bin2hex(random_bytes(6));
while (phrust_handle_request(static function () use ($boot) {
    if (isset($_GET['arm'])) set_time_limit(1);
    if (isset($_GET['slow'])) {
        $stop = microtime(true) + 3;
        while (microtime(true) < $stop) {}
    }
    header('X-Worker: ' . $boot);
    echo ini_get('max_execution_time');
})) {}
"""
    with tempfile.TemporaryFile() as logs:
        with server(1, source=source, in_process=in_process, stderr=logs) as (_, port, _, _):
            status, body, boot = fetch(port, "/?arm")
            assert status == 200 and body == b"1" and boot
            time.sleep(1.4)
            assert fetch(port, "/") == (200, b"1", boot)
            time.sleep(1.4)
        logs.seek(0)
        output = logs.read().lower()
        assert b"fatal error" not in output and b"maximum execution time" not in output, output

    # The next handler still has a PHP execution limit, distinct from
    # Phrust's five-second request deadline.
    with tempfile.TemporaryFile() as logs:
        with server(1, source=source, in_process=in_process, stderr=logs) as (_, port, _, _):
            boot = fetch(port, "/?arm")[2]
            assert fetch(port, "/?slow")[0] == 500
            status, _, recovered = fetch(port, "/")
            assert status == 200 and recovered and recovered != boot
        logs.seek(0)
        assert b"maximum execution time" in logs.read().lower()


def stalled_worker():
    with tempfile.TemporaryDirectory() as directory:
        script = Path(directory) / "index.php"
        script.write_text(WORKER.replace("usleep(1500000);", "sleep(60);"))
        port, status = ports()
        proc = subprocess.Popen(
            [BINARY, "serve", "--listen", f"{HOST}:{port}", "--mode", "worker",
             "--children", "1", "--request-timeout", "1", "--handler", script,
             "--worker", script, "--status-listen", f"{HOST}:{status}", "--in-process"],
            stderr=subprocess.PIPE,
        )
        try:
            for _ in range(250):
                try:
                    if fetch(status, "/ready")[0] == 200:
                        break
                except OSError:
                    pass
                time.sleep(.02)
            assert fetch(port, "/?pause")[0] == 504
            assert fetch(status, "/health")[0] == 200
            assert fetch(status, "/ready")[0] == 503
            _, errors = proc.communicate(timeout=38)
            assert proc.returncode == 1 and b"all PHP workers remain over deadline" in errors, errors
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()


def deadline_and_drain():
    with server(1, deadline=1) as (_, port, status, root):
        boot = fetch(port, "/")[2]
        assert fetch(port, "/?spin")[0] == 504
        recovered = fetch(port, "/")[2]
        assert recovered and recovered != boot
        assert fetch(port, "/?pause")[0] == 504
        assert fetch(status, "/ready")[0] == 503
        metrics = fetch(status, "/metrics")[1].decode().splitlines()
        assert "phrust_pool_busy 1" in metrics
        assert 'phrust_pool_overdue{pool="default"} 1' in metrics
        assert 'phrust_worker_timeouts_total{pool="default"} 2' in metrics
        assert 'phrust_dispatch_seconds_count{pool="default"} 4' in metrics
        assert 'phrust_dispatch_seconds_bucket{pool="default",le="+Inf"} 4' in metrics
        assert fetch(port, "/")[2] != recovered
        assert fetch(status, "/ready")[0] == 200
        assert not (root / "completed").exists()
    with server(1) as (proc, port, _, root), ThreadPoolExecutor(max_workers=1) as pool:
        request = pool.submit(fetch, port, "/?pause")
        for _ in range(150):
            if (root / "started").exists():
                break
            time.sleep(.005)
        assert (root / "started").exists()
        proc.terminate()
        assert request.result()[0] == 200
        assert (root / "completed").exists()
        assert proc.wait(4) == 0


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    for test in (head_then_get, startup_failure, parallel, recycling, queued_recycling,
                 persistent_resources, request_stream_lifetime, live_worker_memory,
                 frequent_recycling, memory_recycling, deadline_and_drain,
                 deadline_after_disconnect, worker_execution_timer, stalled_worker):
        test()
        print(test.__name__, "passed", flush=True)
