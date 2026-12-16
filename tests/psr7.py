"""Install php/psr7 via Composer or pass PSR7_AUTOLOAD pointing to its dependencies."""
import hashlib
import http.client
import json
import os
from pathlib import Path
import sys

from in_process import HOST, server

ROOT = Path(__file__).resolve().parents[1]
AUTOLOAD = Path(os.getenv('PSR7_AUTOLOAD', ROOT / 'php/psr7/vendor/autoload.php')).resolve()
HANDLER = r"""<?php
use GuzzleHttp\Psr7\Response;
use Psr\Http\Message\ServerRequestInterface;
use Phrust\Psr7\Worker;

require AUTOLOAD;
require_once BRIDGE;
$last = null;
Worker::run(static function (ServerRequestInterface $request) use (&$last) {
    $path = $request->getUri()->getPath();
    if ($path === '/empty') return new Response(204, [], 'forbidden');
    if ($path === '/big') {
        $response = new Response(200, [], str_repeat('abc', 65536));
        $response->getBody()->seek(100);
        return $response;
    }
    $upload = $request->getUploadedFiles()['data']['picture'][0] ?? null;
    $row = [
        'method' => $request->getMethod(), 'target' => $request->getRequestTarget(),
        'uri' => (string) $request->getUri(), 'version' => $request->getProtocolVersion(),
        'server' => $request->getServerParams()['REMOTE_ADDR'],
        'labels' => $request->getHeader('X-Label'), 'query' => $request->getQueryParams(),
        'cookies' => $request->getCookieParams(), 'parsed' => $request->getParsedBody(),
        'body' => hash('sha256', (string) $request->getBody()),
        'last' => $last === null ? null : hash('sha256', (string) $last->getBody()),
        'file' => $upload ? [$upload->getClientFilename(), (string) $upload->getStream()] : null,
    ];
    $last = $request;
    return new Response(201, [
        'Content-Type' => 'application/json', 'Location' => '/next',
        'Set-Cookie' => ['a=1', 'b=2'], 'X-Reply' => ['one', 'two'],
        'Connection' => 'X-Local', 'X-Local' => 'drop',
    ], json_encode($row, JSON_THROW_ON_ERROR));
});
"""


def call(port, target, payload=None, headers=(), method=None, status=201):
    conn = http.client.HTTPConnection(HOST, port, timeout=5)
    try:
        conn.putrequest(method or ('POST' if payload is not None else 'GET'), target, skip_host=True)
        conn.putheader('Host', 'example.test:8090')
        for key, value in headers:
            conn.putheader(key, value)
        if payload is not None:
            conn.putheader('Content-Length', str(len(payload)))
        conn.endheaders(payload)
        response = conn.getresponse()
        raw = response.read()
        assert response.status == status, (response.status, raw[:200])
        if status != 201 or method == 'HEAD':
            return raw
        assert response.headers.get_all('Set-Cookie') == ['a=1', 'b=2']
        assert response.headers.get_all('X-Reply') == ['one', 'two']
        assert response.getheader('X-Local') is None
        return json.loads(raw)
    finally:
        conn.close()


def exercise(local, mode):
    source = HANDLER.replace('AUTOLOAD', json.dumps(str(AUTOLOAD))).replace(
        'BRIDGE', json.dumps(str(ROOT / 'php/psr7/src/Worker.php')))
    with server(1, source=source, extra=f'request_format="{mode}"', in_process=local) as (_, port, _, _):
        path = '/a%2Fb?tag=a%2Bb&n=2'
        row = call(port, path, headers=[('X-Label', 'first'), ('Cookie', 'flavour=vanilla'),
                                        ('X-Forwarded-Proto', 'https')])
        assert row['uri'] == 'http://example.test:8090' + path and row['target'] == path, row
        assert row['version'] == '1.1' and row['server'] == HOST
        assert row['method'] == 'GET' and row['query'] == {'tag': 'a+b', 'n': '2'}
        assert row['cookies'] == {'flavour': 'vanilla'} and row['labels'] == ['first']
        assert row['parsed'] is None
        binary = bytes(range(256)) * 300
        row = call(port, '/binary', binary, [('Content-Type', 'application/octet-stream')], 'PATCH')
        assert row['cookies'] == row['query'] == row['labels'] == []
        assert row['method'] == 'PATCH' and row['body'] == hashlib.sha256(binary).hexdigest()
        row = call(port, '/form', b'key=a+b', [('Content-Type', 'application/x-www-form-urlencoded')])
        assert row['parsed'] == {'key': 'a b'} and row['last'] == hashlib.sha256(binary).hexdigest()
        form = (b'--PhrustBoundary\r\nContent-Disposition: form-data; name="key"\r\n\r\none\r\n'
                b'--PhrustBoundary\r\nContent-Disposition: form-data; name="data[picture][]"; '
                b'filename="one.txt"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--PhrustBoundary--\r\n')
        row = call(port, '/upload', form, [('Content-Type', 'multipart/form-data; boundary=PhrustBoundary')])
        assert row['file'] == ['one.txt', 'hello'] and row['parsed'] == {'key': 'one'}, row
        row = call(port, '/json', b'{"value":2}', [('Content-Type', 'application/json')])
        assert row['parsed'] is None and row['file'] is None
        assert row['body'] == hashlib.sha256(b'{"value":2}').hexdigest()
        if mode == 'native':
            row = call(port, '/repeat', headers=[('X-Label', 'one'), ('x-label', 'two')])
            assert row['labels'] == ['one', 'two']
        assert call(port, '/head', method='HEAD') == b''
        assert call(port, '/empty', status=204) == b''
        assert call(port, '/big', status=200) == b'abc' * 65536
        assert call(port, '/after')['file'] is None


if __name__ == '__main__':
    if not __debug__ or not AUTOLOAD.is_file():
        raise SystemExit('Install the php/psr7 dependencies and enable assertions')
    for local in ([False] if '--process-only' in sys.argv else [True, False]):
        for mode in ('cgi', 'native'):
            exercise(local, mode)
            print('in-process' if local else 'process', mode, 'PSR-7 passed', flush=True)
