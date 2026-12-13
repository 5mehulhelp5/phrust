"""Black-box regression tests. Run with python3 tests/production.py target/release/phrust."""
import contextlib
import http.client
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

HOST = "127.0.0.1"
BINARY = Path(sys.argv[1] if len(sys.argv) > 1 else "target/release/phrust").resolve()


def get(port, path, timeout=4, *, method="GET"):
    conn = http.client.HTTPConnection(HOST, port, timeout=timeout)
    try:
        conn.request(method, path)
        response = conn.getresponse()
        return response.status, response.read().decode().strip()
    finally:
        conn.close()


def ports():
    with socket.socket() as a, socket.socket() as b:
        a.bind((HOST, 0))
        b.bind((HOST, 0))
        return a.getsockname()[1], b.getsockname()[1]


@contextlib.contextmanager
def server(handler, worker=False, options=(), ready=True):
    port, status = ports()
    with tempfile.TemporaryDirectory(prefix="phrust-check-") as directory:
        root = Path(directory).resolve()
        index = root / "index.php"
        (root / "style.css").write_text("body {margin:0}")
        if worker:
            handler = "while (phrust_handle_request(static function () {" + handler + "})) {}"
        index.write_text("<?php " + handler)
        command = [BINARY, "serve", "--listen", f"{HOST}:{port}",
                   "--status-listen", f"{HOST}:{status}", "--docroot", root,
                   "--children", "1", "--shutdown-grace", "5"]
        if worker:
            command.extend(["--mode", "worker", "--worker", index])
        command.extend(options)
        with (root / "server.log").open("wb") as log:
            proc = subprocess.Popen(command, stdout=log, stderr=log,
                                    env=dict(os.environ, TMPDIR=str(root), RUST_LOG="info"))
            try:
                for _ in range(250):
                    if proc.poll() is not None:
                        raise RuntimeError((root / "server.log").read_text()[-500:])
                    try:
                        if get(status, "/ready" if ready else "/health", 1)[0] == 200:
                            break
                    except OSError:
                        pass
                    time.sleep(.02)
                else:
                    raise RuntimeError("The status listener did not start")
                yield port, status, root, proc
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()


def head_then_get():
    # One worker must be able to write again after PHP suppresses a HEAD body.
    for options in ([], ["--direct", "true"]):
        with server('global $count; echo ++$count;', True, options) as (port, _, _, _):
            assert get(port, "/") == (200, "1")
            for count in (3, 5):
                assert get(port, "/", method="HEAD") == (200, "")
                assert get(port, "/") == (200, str(count))


def readiness():
    # A syntactically valid worker entry point which returns before its loop.
    with tempfile.TemporaryDirectory() as d:
        early = Path(d).resolve() / "early.php"
        early.write_text("<?php return;")
        with server("", options=["--mode", "worker", "--worker", early],
                    ready=False) as (_, status, root, _):
            for _ in range(2):
                assert get(status, "/ready")[0] == 503
                assert "phrust_pool_live 0" in get(status, "/metrics")[1].splitlines()
                time.sleep(.25)
            assert "slowing down" in (root / "server.log").read_text()


def route_readiness():
    with tempfile.TemporaryDirectory() as d:
        path = Path(d)
        route = path / "route.php"
        route.write_text("""<?php
            while (!file_exists(__DIR__.'/go')) usleep(10000);
            while (phrust_handle_request(static function () { echo 'route'; })) {}
        """)
        config = path / "phrust.toml"
        config.write_text(f'[[pool.route]]\nprefix="/api"\nchildren=1\nworker="{route}"\n')
        with server("echo 'main';", True, ["--config", config], ready=False) as (port, status, _, _):
            assert get(port, "/") == (200, "main")
            assert get(status, "/ready")[0] == 503
            assert 'phrust_pool_live{pool="/api"} 0' in get(status, "/metrics")[1].splitlines()
            (path / "go").touch()
            assert get(port, "/api") == (200, "route")
            for _ in range(100):
                if get(status, "/ready")[0] == 200:
                    return
                time.sleep(.01)
            raise AssertionError("route pool never became ready")


def failures():
    code = "if (isset($_GET['fail'])) throw new RuntimeException('check'); echo getmypid();"
    for mode in ("request-cycle", "worker"):
        with server(code, worker=mode == "worker") as (port, _, _, _):
            before = get(port, "/")[1]
            status, body = get(port, "/?fail=1")
            after = get(port, "/")[1]
            assert (status, body) == (500, "Internal Server Error")
            assert before.isdigit() and after.isdigit() and before != after


def finalization_errors():
    for worker, hook in [(False, "register_shutdown_function"), (True, "ob_start")]:
        code = """
            if (isset($_GET['fail'])) {
                HOOK(function() { throw new Exception('cleanup failed'); });
                echo 'partial';
            } else echo getmypid();
        """.replace("HOOK", hook)
        with server(code, worker) as (port, _, root, _):
            before = get(port, "/")[1]
            assert get(port, "/?fail=1") == (500, "Internal Server Error")
            after = get(port, "/")[1]
            assert before.isdigit() and after.isdigit() and before != after
            assert "cleanup failed" in (root / "server.log").read_text()


def pss(pid):
    with open(f"/proc/{pid}/smaps_rollup") as stats:
        return next(int(line.split()[1]) for line in stats if line.startswith("Pss:"))


def heap():
    query = "/?" + "&".join(f"p{i}=vvvvvvvvvv" for i in range(30))
    code = """
        echo getmypid().' '.memory_get_usage().' '.count($_GET).' '.
             (int)(filter_input(INPUT_GET, 'p0') === 'vvvvvvvvvv').' '.
             count($_COOKIE).' '.count($_POST).' '.count($_FILES);
    """
    multipart = (b"--test\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nvalue\r\n"
                 b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n"
                 b"Content-Type: text/plain\r\n\r\nhello\r\n--test--\r\n")
    for mode in ("request-cycle", "worker", "preboot", "direct"):
        options = ["--" + mode, "true"] if mode in ("preboot", "direct") else []
        with server(code, mode != "request-cycle", options) as (port, _, _, _):
            time.sleep(.1)
            readings, memory, pids = {}, {}, set()
            conn = http.client.HTTPConnection(HOST, port, timeout=4)
            try:
                for i in range(1, 1202):
                    rich = 101 <= i <= 1101
                    if rich:
                        conn.request("POST", query, multipart, {
                            "Content-Type": "multipart/form-data; boundary=test",
                            "Cookie": "item=one",
                        })
                    else:
                        conn.request("GET", "/")
                    response = conn.getresponse()
                    pid, size, *fields = map(int, response.read().split())
                    assert response.status == 200
                    assert fields == ([30, 1, 1, 1, 1] if rich else [0]*5), (mode, i, fields)
                    pids.add(pid)
                    if i in (100, 101, 201, 601, 1101, 1201):
                        readings[i] = size
                        memory[i] = pss(pid)
            finally:
                conn.close()
            assert len(pids) == 1
            print(mode, "heap bytes", readings, "PSS KiB", memory)
            assert readings[1101] - readings[201] < 65536, mode
            assert readings[1201] - readings[100] < 65536, mode
            assert memory[1101] - memory[201] < 2048, mode


def recycle():
    with server("echo getmypid();", True, ["--requests-per-child", "2"]) as (port, _, root, _):
        pids = set()
        for _ in range(28):
            status, pid = get(port, "/")
            if status != 200 or not pid.isdigit():
                raise RuntimeError("Recycling test received an unexpected response")
            pids.add(pid)
        assert len(pids) == 14
        assert "slowing down" not in (root / "server.log").read_text()


def download():
    with server("echo 'ok';") as (port, _, root, proc):
        (root / "large.txt").write_bytes(b"x" * (8 * 1024 * 1024))
        conn = http.client.HTTPConnection(HOST, port, timeout=6)
        try:
            conn.request("GET", "/large.txt")
            response = conn.getresponse()
            expected = response.length
            received = len(response.read(65536))
            proc.terminate()
            time.sleep(.1)
            try:
                while block := response.read(65536):
                    received += len(block)
            except ConnectionResetError:
                pass
            proc.wait(timeout=6)
            assert proc.returncode == 0
            assert expected == received == 8 * 1024 * 1024, received
        finally:
            conn.close()


def disconnect():
    handler = """
        if (isset($_GET['slow'])) {
            file_put_contents(__DIR__.'/started', '1');
            usleep(1200000);
            file_put_contents(__DIR__.'/finished', '1', FILE_APPEND);
        }
        echo 'done';
    """
    with server(handler) as (port, status, root, _):
        try:
            get(port, "/?slow=1", .25)
        except TimeoutError:
            pass
        time.sleep(.1)
        lines = get(status, "/metrics")[1].splitlines()
        busy = [s for s in lines if s.startswith("phrust_pool_busy ")]
        running = (root / "started").exists() and not (root / "finished").exists()
        assert running and busy == ["phrust_pool_busy 1"]
        assert get(status, "/ready")[0] == 200
        assert get(port, "/") == (200, "done")
        assert (root / "finished").read_text() == "1"


def directory_settings():
    handler = "echo 'limit='.ini_get('max_input_vars').' count='.count($_GET);"
    query = "a=1&b=2&c=3&d=4"
    with server(handler) as (port, _, root, _):
        (root / ".user.ini").write_text("max_input_vars=2\n")
        sub = root / "sub"
        sub.mkdir()
        (sub / "index.php").write_text("<?php " + handler)
        (sub / ".user.ini").write_text("max_input_vars=3\n")
        for path, limit in [("/", 2), ("/sub/index.php", 3), ("/", 2)]:
            assert get(port, path + "?" + query) == (200, f"limit={limit} count={limit}")
        cgi = shutil.which("php-cgi")
        if cgi:
            env = dict(REDIRECT_STATUS="1", SERVER_PROTOCOL="HTTP/1.1",
                       DOCUMENT_ROOT=str(root), SCRIPT_NAME="/index.php",
                       SCRIPT_FILENAME=str(root / "index.php"),
                       QUERY_STRING=query, REQUEST_METHOD="GET")
            output = subprocess.run([cgi], env=env, capture_output=True, timeout=4, check=True)
            assert output.stdout.decode().strip().splitlines()[-1] == "limit=2 count=2"


def direct():
    for flag in ("false", "true"):
        with server("echo $_SERVER['REQUEST_URI'];", True, ["--direct", flag]) as (port, _, _, _):
            time.sleep(.1)
            uri = get(port, "/return?next=https://example.com/thanks")[1]
            with socket.create_connection((HOST, port), timeout=3) as sock:
                sock.sendall(b"HEAD /style.css HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                with sock.makefile("rb") as stream:
                    head, _, body = stream.read().partition(b"\r\n\r\n")
            assert uri == "/return?next=https://example.com/thanks"
            assert head.split()[1] == b"200" and body == b""


def deadline():
    script = """
        if (isset($_GET['slow'])) {
            sleep(4);
            file_put_contents(__DIR__.'/late', '1');
        }
        echo getmypid();
    """
    for worker in (False, True):
        with server(script, worker, ["--request-timeout", "1"]) as (port, _, root, _):
            before = get(port, "/")[1]
            assert get(port, "/?slow=1", 3)[0] == 502
            status, after = get(port, "/")
            assert status == 200 and before != after and not (root / "late").exists()


def output_cap():
    script = "if (isset($_GET['big'])) echo str_repeat('x', 33554433); else echo 'ok';"
    with server(script, True) as (port, _, _, _):
        assert get(port, "/?big=1") == (500, "Internal Server Error")
        assert get(port, "/") == (200, "ok")


def body_budget():
    with server("echo 'ok';") as (port, _, _, _), contextlib.ExitStack() as stack:
        # Expect/continue confirms that a reservation was made before we try the next one.
        for n in range(5):
            sock = stack.enter_context(socket.create_connection((HOST, port), timeout=3))
            sock.sendall(b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 33554432\r\n"
                         b"Expect: 100-continue\r\n\r\n")
            reply = sock.makefile("rb").readline()
            assert reply.split()[1] == (b"100" if n < 4 else b"503"), reply
        assert get(port, "/") == (200, "ok")


def drain_upload():
    with server("echo file_get_contents('php://input');") as (port, status, _, proc):
        with socket.create_connection((HOST, port), timeout=3) as sock:
            sock.sendall(b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n"
                         b"Expect: 100-continue\r\n\r\n")
            stream = sock.makefile("rb")
            assert stream.readline().split()[1] == b"100"
            assert stream.readline() == b"\r\n"
            proc.terminate()
            time.sleep(.15)
            assert get(status, "/ready")[0] == 503
            sock.sendall(b"hello")
            assert stream.read().endswith(b"\r\n\r\nhello")
            assert proc.wait(5) == 0


def queue_deadline():
    script = """
        if (isset($_GET['slow'])) sleep(12);
        file_put_contents(__DIR__.'/calls', '1', FILE_APPEND);
        echo 'done';
    """
    with server(script) as (port, status, root, _):
        conn = http.client.HTTPConnection(HOST, port, timeout=16)
        try:
            conn.request("GET", "/?slow=1")
            for _ in range(100):
                if "phrust_pool_busy 1" in get(status, "/metrics")[1].splitlines():
                    break
                time.sleep(.01)
            assert get(port, "/?queued=1", 13)[0] == 503
            assert conn.getresponse().read() == b"done"
            assert get(port, "/") == (200, "done")
            assert (root / "calls").read_text() == "11"
        finally:
            conn.close()


def process_store():
    # Normal RSHUTDOWN must save before recycling a single-request process.
    code = """
    session_id('fixture');
    if (!session_start()) throw new Exception('open');
    $_SESSION['views'] = ($_SESSION['views'] ?? 0) + 1;
    echo getmypid(), ' ', $_SESSION['views'], ' ', phrust_cache_increment('views');
    """
    with tempfile.TemporaryDirectory() as directory:
        config = Path(directory) / "store.toml"
        config.write_text(f"""
[php]
ini = "session.save_handler=phrust"
[store]
backend = "lmdb"
path = "{directory}/shared"
""")
        options = ["--config", config, "--mode", "request-cycle", "--requests-per-child", "1"]
        with server(code, options=options) as (port, _, _, _):
            pids = set()
            for n in range(1, 5):
                status, raw = get(port, "/")
                assert status == 200, raw
                pid, views, counter = map(int, raw.split())
                assert (views, counter) == (n, n)
                pids.add(pid)
            assert len(pids) == 4


def configuration():
    for flag in ("--children", "--request-timeout"):
        result = subprocess.run([BINARY, "serve", "--handler", "index.php", flag, "0"],
                                capture_output=True, timeout=3)
        assert result.returncode == 2 and b"positive" in result.stderr

    with tempfile.TemporaryDirectory() as d:
        path = Path(d) / "phrust.toml"
        index = Path(d) / "public"
        index.mkdir()
        (index / "index.php").write_text("<?php echo 'ok';")
        sample = Path("docs/configuration.md").read_text().split("```toml")[1].split("```")[0]
        port, _ = ports()
        sample = sample.replace("/srv/app", d).replace("0.0.0.0:8080", f"{HOST}:{port}")
        path.write_text(sample)
        with socket.socket() as taken:
            taken.bind((HOST, 0))
            taken.listen()
            duplicate = subprocess.run([BINARY, "serve", "--config", path, "--status-listen",
                                        f"{HOST}:{taken.getsockname()[1]}"], capture_output=True, timeout=4)
            assert duplicate.returncode == 1 and b"cannot bind status listener" in duplicate.stderr
        proc = subprocess.Popen([BINARY, "serve", "--config", path, "--children", "1"])
        try:
            for _ in range(100):
                try:
                    assert get(port, "/") == (200, "ok")
                    break
                except OSError:
                    time.sleep(.03)
            else:
                raise RuntimeError("Documented config did not start")
        finally:
            proc.terminate()
            proc.wait(5)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    for check in (head_then_get, readiness, route_readiness, failures, finalization_errors, disconnect, download, heap, directory_settings,
                  direct, recycle, deadline, output_cap, body_budget, drain_upload,
                  queue_deadline, process_store, configuration):
        print(check.__name__, flush=True)
        check()
