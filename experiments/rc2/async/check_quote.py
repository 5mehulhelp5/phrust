"""Run the AMPHP guide verbatim with alternating currencies on one worker."""
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from lab import BIN, HOST


def check():
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = sock.getsockname()[1]

    def quote(currency):
        client = HTTPConnection(HOST, port, timeout=4)
        try:
            client.request('GET', '/quote', headers={'X-Currency': currency})
            response = client.getresponse()
            assert response.getheader('Content-Type') == 'application/json'
            body = json.loads(response.read())
            if currency == 'XXX':
                assert response.status == 400 and body == {'error': 'Use EUR or PLN'}
            else:
                assert response.status == 200 and body == {
                    'currency': currency, 'amount': {'EUR': 1200, 'PLN': 5100}[currency]}
        finally:
            client.close()

    with tempfile.TemporaryDirectory() as tmp:
        config = Path(tmp) / 'quote.toml'
        config.write_text(Path(__file__).with_name('quote.toml').read_text()
                          .replace('127.0.0.1:8181', f'{HOST}:{port}'))
        proc = subprocess.Popen([BIN / 'phrust', 'serve', '--config', config],
                                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        try:
            for _ in range(160):
                if proc.poll() is not None:
                    raise RuntimeError('Worker stopped before startup')
                try:
                    quote('XXX')
                    break
                except ConnectionRefusedError:
                    time.sleep(.025)
            else:
                raise RuntimeError('Server did not start')
            with ThreadPoolExecutor(12) as clients:
                list(clients.map(quote, ['EUR', 'PLN', 'XXX', 'PLN', 'EUR'] * 40))
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                _, errors = proc.communicate(timeout=6)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            assert proc.returncode == 0 and b'Warning:' not in errors, errors[-900:]
        assert b'php: {"served":201,"peak":2}' in errors, errors[-900:]
        print('AMPHP guide passed with 201 responses and two concurrent slots')


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    check()
