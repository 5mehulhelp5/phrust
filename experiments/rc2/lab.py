"""Loopback-only controls and the deterministic delayed TCP dependency."""
import asyncio
import hashlib
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BIN = Path(os.getenv('LAB_BIN', ROOT / 'target/zts/release'))
HOST = '127.0.0.1'
HELLO = b'{"message":"Hello, World!"}'
value = b'phrust'
for _ in range(750):
    value = hashlib.sha256(value).digest()
CPU = b'{"digest":"' + value.hex().encode() + b'"}'


def token(label, body=b''):
    return hashlib.sha256(label.encode() + b'\0' + body).hexdigest()


class Backend:
    """Hold only synthetic messages. The test gate requires real overlap."""
    def __init__(self):
        self.loop = asyncio.new_event_loop()
        self.thread = threading.Thread(target=self.loop.run_forever)
        self.active = self.peak = 0
        self.gate = []
        self.gate_keys = set()
        self.delays = {}
        self.started = threading.Event()

    def __enter__(self):
        self.thread.start()
        self.server = asyncio.run_coroutine_threadsafe(
            asyncio.start_server(self.handle, HOST, 0), self.loop).result(3)
        self.port = self.server.sockets[0].getsockname()[1]
        return self

    def __exit__(self, *_):
        async def shutdown():
            self.server.close()
            await self.server.wait_closed()
            tasks = [t for t in asyncio.all_tasks() if t is not asyncio.current_task()]
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)

        asyncio.run_coroutine_threadsafe(shutdown(), self.loop).result(4)
        self.loop.call_soon_threadsafe(self.loop.stop)
        self.thread.join()
        self.loop.close()

    async def respond(self, key, writer, payload):
        self.active += 1
        self.peak = max(self.peak, self.active)
        self.started.set()
        try:
            if key in self.gate_keys:
                event = self.loop.create_future()
                self.gate.append((key, event))
                if len(self.gate) == len(self.gate_keys):
                    # Keep even an 80-call reverse release well inside the HTTP deadline.
                    spacing = min(.005, .100 / len(self.gate_keys))
                    for i, (_, ready) in enumerate(reversed(self.gate)):
                        self.loop.call_later(spacing * i, ready.set_result, True)
                await event
            else:
                await asyncio.sleep(self.delays.get(key, .020))
            writer.write(payload)
            await writer.drain()
        finally:
            self.active -= 1

    async def handle(self, reader, writer):
        try:
            line = await asyncio.wait_for(reader.readline(), 2)
            if len(line) != 65:
                return
            key = line.decode().strip()
            await self.respond(key, writer, line)
        except (ConnectionError, asyncio.TimeoutError):
            pass
        finally:
            writer.close()


def fetch(port, path, body=None, label=''):
    client = http.client.HTTPConnection(HOST, port, timeout=5)
    try:
        headers = {'X-Probe': label} if label else {}
        client.request('POST' if body is not None else 'GET', path, body, headers)
        res = client.getresponse()
        return res.status, res.read()
    finally:
        client.close()


def state(port):
    code, data = fetch(port, '/state')
    assert code == 200, (code, data)
    return json.loads(data)


@contextmanager
def serve(backend, slots, *, workers=1, check_bridge=False, driver='fibers', framework='', configured=False,
          lifecycle='zts'):
    """Zero slots uses the stock native server. TOML supports a cap per worker."""
    assert not slots or workers == 1 or configured
    assert lifecycle in ('request-cycle', 'process', 'zts')
    assert lifecycle == 'zts' or (configured and not slots)
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = sock.getsockname()[1]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        env = dict(os.environ, RC2_PORT=str(port), RC2_SLOTS=str(slots),
                   RC2_BACKEND_PORT=str(backend.port), TOKIO_WORKER_THREADS='2', RUST_LOG='warn',
                   RC2_DRIVER=driver, RC2_FRAMEWORK=framework,
                   RC2_CHECK_BRIDGE='1' if check_bridge else '0')
        if configured:
            assert driver == 'amp'
            # Only TOML selects the driver and slot count in this mode.
            env.pop('RC2_DRIVER')
            env.pop('RC2_SLOTS')
            env.pop('RC2_PORT')
            env['RC2_APP_ROOT'] = str(root)
            for path in ('storage/logs', 'storage/framework/views', 'bootstrap/cache', 'config'):
                (root / path).mkdir(parents=True, exist_ok=True)
        if slots and not configured:
            args = [BIN / 'phrust-fiber-lab']
        else:
            config = root / 'phrust.toml'
            script = HERE / ('async/worker.php' if configured else 'baseline.php')
            amphp = f'amphp = true\namphp_concurrency = {slots}' if slots else ''
            if configured and not slots:
                amphp = 'amphp = false'
            worker = f'worker = "{script}"'
            mode = 'worker'
            fmt = 'native'
            if lifecycle == 'request-cycle':
                script = HERE / 'async/cycle.php'
                mode, fmt, worker = 'request-cycle', 'cgi', ''
            config.write_text(f"""
[server]
listen = "{HOST}:{port}"
request_timeout = 3
shutdown_grace = 4
[php]
handler = "{script}"
{worker}
[php.directives]
"opcache.enable" = true
"opcache.jit_buffer_size" = "0"
[pool]
mode = "{mode}"
children = {workers}
in_process = {str(lifecycle == 'zts').lower()}
request_format = "{fmt}"
requests_per_child = 0
{amphp}
""")
            args = [BIN / 'phrust', 'serve', '--config', config]
        if os.getenv('SERVER_CPUS'):
            args = ['taskset', '-c', os.environ['SERVER_CPUS'], *args]
        with tempfile.TemporaryFile() as logs:
            proc = subprocess.Popen(args, env=env, stdout=logs, stderr=logs)
            try:
                for _ in range(200):
                    if proc.poll() is not None:
                        break
                    try:
                        if fetch(port, '/json') == (200, HELLO):
                            break
                    except OSError:
                        pass
                    time.sleep(.015)
                else:
                    raise RuntimeError('No HTTP listener')
                assert proc.poll() is None
                summary = {}
                yield proc, port, summary
            finally:
                if proc.poll() is None:
                    proc.terminate()
                try:
                    code = proc.wait(8)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise
                logs.seek(0)
                data = logs.read().decode(errors='replace')
                if os.getenv('RC2_SHOW_LOG'):
                    print(data[-1500:], file=sys.stderr)
                assert code == 0, (code, data[-1500:])
                assert 'Fatal error' not in data and 'Warning:' not in data, data[-1500:]
                if slots:
                    stats = [json.loads(s.removeprefix('php: ')) for s in data.splitlines()
                             if s.startswith('php: {"served":')]
                    assert len(stats) == workers, data[-1500:]
                    assert all(0 <= s['peak'] <= slots for s in stats), stats
                    summary.update(served=sum(s['served'] for s in stats),
                                   peak=max(s['peak'] for s in stats), workers=stats)
                    assert summary['served'] > 0, stats
                    if check_bridge:
                        assert 'bridge checks passed' in data, data[-1500:]
