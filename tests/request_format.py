"""Black-box checks for configurable request delivery. NTS accepts --process-only."""
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from in_process import BINARY, HOST, fetch, ports, server

WORKER = r"""<?php
$handler = static function (?Phrust\Request $input = null): void {
    $values = $input?->serverParams() ?? $_SERVER;
    $keys = ['REQUEST_URI', 'QUERY_STRING', 'REQUEST_METHOD', 'SERVER_NAME',
        'SERVER_PORT', 'SERVER_PROTOCOL', 'SERVER_SOFTWARE', 'REMOTE_ADDR',
        'SCRIPT_NAME', 'PHP_SELF', 'HTTP_HOST', 'HTTP_X_LABEL', 'CONTENT_TYPE',
        'CONTENT_LENGTH', 'HTTP_COOKIE', 'GATEWAY_INTERFACE'];
    echo json_encode([
        'format' => PHRUST_REQUEST_FORMAT,
        'native' => $input !== null,
        'globals' => isset($_SERVER['REQUEST_METHOD']),
        'worker' => __FILE__,
        'script' => $values['SCRIPT_FILENAME'],
        'root' => $values['DOCUMENT_ROOT'],
        'precision' => ini_get('precision'),
        'server' => array_intersect_key($values, array_flip($keys)),
    ], JSON_THROW_ON_ERROR);
};
while (phrust_handle_request($handler)) {}
"""


def read(port, path, mode, root, body=None, headers=None, *, script='index.php',
         worker=None, precision=None):
    status, raw, _ = fetch(port, path, body, headers)
    assert status == 200, (status, raw[:200])
    response = json.loads(raw)
    assert response['format'] == mode, response
    assert response['native'] == (mode == 'native') and response['globals'] == (mode == 'cgi')
    assert Path(response['worker']) == (worker or root / 'index.php').resolve(), response
    assert Path(response['root']) == root.resolve(), response
    assert Path(response['script']) == (root / script).resolve(), response
    assert response['server']['SCRIPT_NAME'] == '/' + script, response
    if precision is not None:
        assert response['precision'] == precision, response
    return response['server']


def delivery(local, extra=''):
    cases = [('', (), 'cgi'), ('native', (), 'native'),
             ('cgi', ('--request-format', 'native'), 'native'),
             ('native', ('--request-format', 'cgi'), 'cgi')]
    reference = None
    for configured, args, expected in cases:
        settings = extra + (f'\nrequest_format="{configured}"' if configured else '')
        # A nonzero PHP timer must remain usable when the worker boots
        # before fork and starts the next request in a child.
        with server(1, source=WORKER, in_process=local, extra=settings, args=args,
                    ini='precision=14\nmax_execution_time=5') as (_, port, _, root):
            # The worker keeps executing its booted callback. Request metadata
            # and .user.ini follow the file selected for this particular URL.
            (root / 'sub').mkdir()
            (root / 'sub/index.php').write_text('<?php echo "wrong script";')
            (root / 'sub/.user.ini').write_text('precision=8\n')
            read(port, '/sub/', expected, root, script='sub/index.php', precision='8')
            read(port, '/', expected, root, precision='14')
            for host in ['example.test:8090', '[::1]:8090']:
                row = read(port, '/items?a=2%20b', expected, root, b'ABC', {
                    'Host': host, 'X-Label': 'RC2', 'Content-Type': 'text/plain', 'Cookie': 'x=one',
                })
                assert row['SERVER_NAME'] == host[:-5] and row['SERVER_PORT'] == '8090', row
                assert row['REQUEST_URI'] == '/items?a=2%20b'
                assert row['CONTENT_TYPE'] == 'text/plain' and row['CONTENT_LENGTH'] == '3'
                assert row['HTTP_X_LABEL'] == 'RC2' and row['HTTP_COOKIE'] == 'x=one'
                assert row['REMOTE_ADDR'] == HOST
                if host == 'example.test:8090':
                    if reference is None:
                        reference = row
                    assert row == reference, (row, reference)
                row = read(port, '/next', expected, root, headers={'Host': 'example.test'})
                assert row['SERVER_PORT'] == '80' and row['QUERY_STRING'] == ''
                assert 'HTTP_COOKIE' not in row and 'HTTP_X_LABEL' not in row


def routes():
    with tempfile.TemporaryDirectory() as directory:
        script = Path(directory) / 'worker.php'
        script.write_text(WORKER)
        extra = f"""
request_format = "native"
[[pool.route]]
prefix = "/legacy"
children = 1
worker = "{script}"
request_format = "cgi"
[[pool.route]]
prefix = "/inherited"
children = 1
worker = "{script}"
"""
        with server(1, source=WORKER, in_process=False, extra=extra) as (_, port, _, root):
            (root / '.user.ini').write_text('precision=11\n')
            for path, mode in [('/', 'native'), ('/legacy/a', 'cgi'), ('/inherited/a', 'native')]:
                worker = None if path == '/' else script
                row = read(port, path, mode, root, worker=worker, precision='11')
                assert row['REQUEST_URI'] == path


def fixed_handler(local):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        handler = root / 'fixed.php'
        handler.write_text('<?php echo "wrong script";')
        with server(1, source=WORKER, in_process=local,
                    args=['--handler', handler]) as (_, port, _, boot):
            read(port, '/orders', 'cgi', root, script='fixed.php', worker=boot / 'index.php')


def relative_fallback(local):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        worker = root / 'phrust-worker.php'
        worker.write_text(WORKER)
        (root / 'index.php').touch()
        (root / 'asset.php').touch()
        (root / '.user.ini').write_text('precision=12\n')
        extra = '[[routing.fallback]]\nprefix="/assets/"\nscript="asset.php"'
        with server(1, public=Path(os.path.relpath(root)), in_process=local,
                    extra=extra) as (_, port, _, _):
            read(port, '/assets/missing.css', 'cgi', root, script='asset.php',
                 worker=worker, precision='12')


def direct_connection():
    with server(1, limit=2, source=WORKER, in_process=False, extra='direct=true') as (_, port, _, _):
        conn = http.client.HTTPConnection(HOST, port, timeout=5)
        try:
            conn.request('HEAD', '/style.css')
            sock = conn.sock
            response = conn.getresponse()
            assert response.status == 200 and response.read() == b''
            assert response.getheader('Content-Length') == str(len(b'body {}'))
            conn.request('HEAD', '/')
            response = conn.getresponse()
            assert response.status == 200 and response.read() == b''
            assert response.getheader('Content-Length') is None
            assert response.getheader('Connection') == 'keep-alive' and conn.sock is sock
            conn.request('GET', '/')
            response = conn.getresponse()
            assert response.status == 200 and response.read()
            assert response.getheader('Connection') == 'close' and conn.sock is None
        finally:
            conn.close()


def reject_legacy():
    with tempfile.TemporaryDirectory() as directory:
        script = Path(directory) / 'legacy.php'
        script.write_text('<?php while (phrust_handle_request(static function () {})) {}')
        port, _ = ports()
        cmd = [BINARY, 'serve', '--listen', f'{HOST}:{port}', '--mode', 'worker',
               '--handler', script, '--worker', script, '--children', '1',
               '--request-format', 'native', '--in-process']
        result = subprocess.run(cmd, capture_output=True, timeout=8)
        assert result.returncode == 1 and b'callback accepting Phrust' in result.stderr, result.stderr


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run with assertions enabled')
    if '--process-only' not in sys.argv:
        delivery(True)
        fixed_handler(True)
        relative_fallback(True)
        reject_legacy()
        print('ZTS configuration passed', flush=True)
    for extra in ('', 'direct = true', 'preboot = true'):
        delivery(False, extra)
        print('process configuration passed', extra, flush=True)
    fixed_handler(False)
    relative_fallback(False)
    direct_connection()
    routes()
    print('route configuration passed', flush=True)
