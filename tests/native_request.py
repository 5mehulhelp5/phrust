"""Black-box tests for the opt-in worker input API. Pass --process-only on NTS."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.client
import json
import sys

from in_process import HOST, fetch, server


HANDLER = r"""<?php
$last = null;
$count = 0;
$boot = bin2hex(random_bytes(6));
$handler = static function (Phrust\Request $r) use (&$last, &$count, $boot) {
    header("X-Worker: ".$boot);
    ++$count;
    if ($last !== null) {
        try {
            $last->path();
            throw new Exception('expired request still readable');
        } catch (Error $e) {
            if (!str_contains($e->getMessage(), 'no longer active')) throw $e;
        }
    }
    $last = $r;
    if ($r->path() === '/exit') { echo 'done'; exit; }
    if ($r->path() === '/fail') { echo 'partial'; throw new Exception('expected failure'); }
    if ($r->path() === '/checks') {
        foreach ([
            static fn() => clone $r,
            static fn() => serialize($r),
            static fn() => new Phrust\Request(),
            static fn() => phrust_handle_request(static fn() => null),
            static fn() => phrust_handle_native_request(static fn() => null),
        ] as $invalid) {
            try { $invalid(); } catch (Throwable $e) { continue; }
            throw new Exception('invalid operation succeeded');
        }
        echo 'ok';
        return;
    }
    if ($r->path() === '/form') {
        http_response_code(201);
        header('X-Form: 1');
    }
    echo json_encode([
        'boot' => $boot, 'n' => $count, 'method' => $r->method(), 'path' => $r->path(),
        'query' => $r->queryString(), 'addr' => $r->remoteAddress(),
        'body' => hash('sha256', $r->body()), 'input' => hash('sha256', file_get_contents('php://input')),
        'header' => $r->header('X-LaBeL'), 'headers' => $r->headers(),
        'get' => $_GET, 'post' => $_POST, 'cookie' => $_COOKIE,
        'marker' => $_SERVER['PHRUST_WORKER'] ?? null,
        'cgi' => isset($_SERVER['HTTP_X_LABEL']) || isset($_SERVER['REQUEST_URI'])
            || isset($_SERVER['REQUEST_METHOD']) || isset($_SERVER['PATH']),
    ], JSON_THROW_ON_ERROR);
};
while (phrust_handle_native_request($handler)) {}
"""


def checked(port, path, body=None, headers=None, status=200):
    code, raw, boot = fetch(port, path, body, headers)
    assert code == status, (code, raw[:150])
    row = json.loads(raw)
    assert row['boot'] == boot and row['marker'] == '1' and not row['cgi']
    assert row['body'] == row['input'] == hashlib.sha256(body or b'').hexdigest()
    assert row['addr'] == HOST
    return row


def lifecycle(local):
    with server(1, source=HANDLER, in_process=local) as (_, port, _, _):
        first = checked(port, '/form?q=a%2Bb', b'k=a+b', {
            'X-Label': 'ALPHA', 'Content-Type': 'application/x-www-form-urlencoded',
            'Cookie': 'flavour=vanilla',
        }, 201)
        assert first['method'] == 'POST' and first['path'] == '/form'
        assert first['query'] == 'q=a%2Bb' and first['get'] == {'q': 'a+b'}
        assert first['post'] == {'k': 'a b'} and first['cookie'] == {'flavour': 'vanilla'}
        assert first['header'] == 'ALPHA'
        second = checked(port, '/empty')
        assert second['boot'] == first['boot'] and second['n'] == 2
        assert second['method'] == 'GET' and second['query'] == '' and second['header'] is None
        assert second['cookie'] == second['post'] == second['get'] == []
        assert fetch(port, '/checks')[:2] == (200, b'ok')
        assert fetch(port, '/exit')[:2] == (200, b'done')
        assert fetch(port, '/', method='HEAD')[:2] == (200, b'')
        assert checked(port, '/after')['boot'] == first['boot']
        checked(port, '/binary', bytes(range(256)) * 1024, {'Content-Type': 'application/octet-stream'})
        conn = http.client.HTTPConnection(HOST, port, timeout=5)
        conn.putrequest('GET', '/headers')
        conn.putheader('X-Label', 'first')
        conn.putheader('x-label', 'second')
        conn.endheaders()
        row = json.loads(conn.getresponse().read())
        conn.close()
        assert row['header'] == 'first'
        assert [v for k, v in row['headers'] if k.lower() == 'x-label'] == ['first', 'second']
        code, raw, _ = fetch(port, '/fail')
        assert code == 500 and b'partial' not in raw
        assert checked(port, '/recovered')['boot'] != first['boot']


def alternate(local):
    script = r"""<?php
    $previous = null;
    $native = static function (Phrust\Request $r) use (&$previous) {
        $previous = $r;
        echo $r->header('x-label'), '|', $_SERVER['REQUEST_URI'] ?? 'absent';
    };
    $cgi = static function () use (&$previous) {
        try { $previous->body(); } catch (Error $e) { echo 'expired|'; }
        echo $_SERVER['REQUEST_URI'], '|', $_SERVER['HTTP_X_LABEL'];
    };
    while (phrust_handle_native_request($native) && phrust_handle_request($cgi)) {}
    """
    with server(1, source=script, in_process=local) as (_, port, _, _):
        for i in range(10):
            assert fetch(port, '/native', headers={'X-Label': str(i)})[:2] == (200, f'{i}|absent'.encode())
            assert fetch(port, '/cgi?q=1', headers={'X-Label': 'normal'})[:2] == (200, b'expired|/cgi?q=1|normal')


def parallel(local):
    with server(4, limit=25, source=HANDLER, in_process=local) as (_, port, _, _):
        def run(i):
            row = checked(port, f'/case/{i}?i={i}', f'body-{i}'.encode(),
                          {'X-Label': str(i), 'Content-Type': 'text/plain'})
            assert row['path'] == f'/case/{i}' and row['get'] == {'i': str(i)}
            assert row['header'] == str(i) and row['n'] <= 25
            return row['boot']
        with ThreadPoolExecutor(12) as clients:
            assert len(set(clients.map(run, range(256)))) >= 11


def sessions(local):
    import store
    source = store.WORKER.replace("phrust_handle_request", "phrust_handle_native_request")
    if local:
        store.lifecycle(store.INI, store.MEMORY, "phrust", source)
    else:
        import tempfile
        with tempfile.TemporaryDirectory() as directory:
            ini = f"session.save_handler=files\nsession.save_path={directory}\nsession.use_strict_mode=1\n"
            with server(1, source=source, ini=ini, in_process=False) as (_, port, _, _):
                store.exercise_lifecycle(port, "files")


def release(local):
    script = r"""<?php
    $previous = null;
    $body = '';
    $handler = static function (Phrust\Request $r) use (&$previous, &$body) {
        if ($previous?->get() !== null) throw new Exception('request leaked');
        echo ini_get('memory_limit'), '|', $body;
        $body = $r->body();
        $previous = WeakReference::create($r);
    };
    while (phrust_handle_native_request($handler)) {}
    """
    with server(1, source=script, ini="memory_limit=192M\n", in_process=local) as (_, port, _, root):
        data = bytes(range(256)) * 16
        override = root / ".user.ini"
        assert fetch(port, '/', data)[:2] == (200, b'192M|')
        override.write_text("memory_limit=160M\n")
        assert fetch(port, '/', b'next')[:2] == (200, b'160M|' + data)
        override.unlink()
        assert fetch(port, '/')[:2] == (200, b'192M|next')


def diagnostics(local):
    script = r"""<?php
    $count = 0;
    $handler = static function (?Phrust\Request $input = null) use (&$count) {
        $before = error_get_last();
        if (isset($_GET['warn'])) {
            @trigger_error($_GET['warn'], E_USER_WARNING);
        }
        echo json_encode([++$count, $before, error_get_last()]);
    };
    while (phrust_handle_request($handler)) {}
    """
    for mode in ('cgi', 'native'):
        with server(1, source=script, extra=f'request_format="{mode}"', in_process=local) as (_, port, _, _):
            for n, warning in enumerate(('first', None, 'second'), 1):
                status, raw, _ = fetch(port, '/?warn=' + warning if warning else '/')
                assert status == 200, raw
                count, before, after = json.loads(raw)
                assert count == n and before is None, raw
                if warning:
                    assert after['message'] == warning and after['type'] == 512, raw
                else:
                    assert after is None, raw


def worker_ini(local):
    script = r"""<?php
    ini_set('memory_limit', '170M');
    $handler = static function (?Phrust\Request $input = null) {
        echo ini_get('memory_limit'), '|', ini_get('precision');
    };
    while (phrust_handle_request($handler)) {}
    """
    for mode in ('cgi', 'native'):
        with server(1, source=script, extra=f'request_format="{mode}"', in_process=local,
                    ini="memory_limit=192M\nprecision=9\n") as (_, port, _, root):
            sub = root / 'sub'
            sub.mkdir()
            (sub / 'index.php').write_text('<?php')
            outer, inner = root / '.user.ini', sub / '.user.ini'
            assert fetch(port, '/')[:2] == (200, b'170M|9')
            outer.write_text('memory_limit=160M\nprecision=8\n')
            assert fetch(port, '/')[:2] == (200, b'160M|8')
            inner.write_text('memory_limit=150M\n')
            assert fetch(port, '/sub/index.php')[:2] == (200, b'150M|8')
            assert fetch(port, '/')[:2] == (200, b'160M|8')
            assert fetch(port, '/sub/index.php')[:2] == (200, b'150M|8')
            outer.unlink()
            inner.unlink()
            assert fetch(port, '/sub/index.php')[:2] == (200, b'170M|9')


def direct():
    with server(1, source=HANDLER, extra="direct=true", in_process=False) as (_, port, _, _):
        row = checked(port, '/direct?i=1', b'direct', {'X-Label': 'local'})
        assert row['path'] == '/direct' and row['get'] == {'i': '1'}
        assert row['header'] == 'local'
        assert checked(port, '/after')['n'] == 2


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run with assertions enabled')
    for local in ([False] if '--process-only' in sys.argv else [True, False]):
        for test in (lifecycle, alternate, release, diagnostics, worker_ini, sessions, parallel):
            test(local)
            print('in-process' if local else 'process', test.__name__, 'passed', flush=True)
    direct()
    print('direct passed', flush=True)
