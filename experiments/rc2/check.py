"""Exercise the lab in a container with --network none. No framework state is shared."""
import hashlib
import json
import socket
import time
from concurrent.futures import ThreadPoolExecutor
from lab import Backend, CPU, HELLO, HOST, fetch, serve, state, token


def check(backend):
    slots = 20
    with serve(backend, slots, check_bridge=True) as (proc, port, summary), ThreadPoolExecutor(40) as pool:
        boot = state(port)
        assert boot['pid'] == proc.pid
        assert not boot['session_api'] and not boot['header_api'], boot
        assert fetch(port, '/cpu') == (200, CPU)
        assert fetch(port, '/timer') == (200, HELLO)
        assert fetch(port, '/missing')[0] == 404
        assert fetch(port, '/check', b'x' * 65537)[0] == 413

        def probe(i):
            label = f'probe-{i}'
            data = bytes(range(256)) + b'\0' + label.encode()
            return label, data

        def verify(i):
            label, body = probe(i)
            query = f'value={i}&tag=a%2Bb'
            code, data = fetch(port, '/check?' + query, body, label)
            expected = dict(boot=boot['boot'], method='POST', query=query, peer=HOST,
                            label=label, hash=hashlib.sha256(body).hexdigest(), result=token(label, body))
            assert code == 200 and json.loads(data) == expected, (i, code, data)

        # The dependency returns nothing until every slot is waiting on a different socket.
        backend.gate_keys = {token(*probe(i)) for i in range(slots)}
        list(pool.map(verify, range(slots)))
        assert len(backend.gate) == slots and backend.peak == slots
        print(f'{slots} simultaneous backend calls on one PHP boot, replies released in reverse order')

        # One stalled call must not hold up an immediate request or other Fibers.
        backend.delays[token('slow')] = .25
        backend.started.clear()
        slow = pool.submit(fetch, port, '/io', None, 'slow')
        assert backend.started.wait(1)
        assert fetch(port, '/json') == (200, HELLO) and not slow.done()
        assert fetch(port, '/exception')[0] == 500
        assert slow.result() == (200, HELLO)
        backend.delays[token('timeout')] = .75
        assert fetch(port, '/io', label='timeout')[0] == 504
        assert fetch(port, '/json') == (200, HELLO)
        time.sleep(.3)
        assert state(port)['streams'] == boot['streams']

        # Close a client during a real wait. Its eventual reply must not reach a later request.
        backend.started.clear()
        with socket.create_connection((HOST, port), timeout=1) as client:
            client.sendall(b'GET /io HTTP/1.1\r\nHost: localhost\r\nX-Probe: slow\r\n\r\n')
            assert backend.started.wait(1)
        list(pool.map(verify, range(slots, 1024)))
        after = state(port)
        assert after['boot'] == boot['boot'] and after['streams'] == boot['streams']
        assert after['heap'] < boot['heap'] + 512 * 1024
        print('1024 unique binary POSTs verified, exception, timeout and disconnect contained', after)
        # Graceful shutdown while the worker is suspended.
        backend.started.clear()
        draining = pool.submit(fetch, port, '/io', None, 'slow')
        assert backend.started.wait(1)
        proc.terminate()
        assert draining.result() == (200, HELLO)
        assert proc.wait(5) == 0
    assert summary['peak'] == slots
    print('graceful drain passed', summary)


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    with Backend() as backend:
        check(backend)
    for slots in [0, 1, 4, 20]:
        with Backend() as backend, serve(backend, slots) as (proc, port, summary):
            info = state(port)
            assert info['zts'] and info['opcache'] and not info['jit'], info
            print('PHP runtime', info, flush=True)
            for path in ['/io', '/timer', '/blocking', '/cpu', '/json']:
                assert fetch(port, path) == (200, CPU if path == '/cpu' else HELLO)
            code, data = fetch(port, '/check?tag=a%2Bb', b'abc\0', 'contrast')
            assert code == 200 and json.loads(data) == dict(
                boot=info['boot'], method='POST', query='tag=a%2Bb', peer=HOST,
                label='contrast', hash=hashlib.sha256(b'abc\0').hexdigest(),
                result=token('contrast', b'abc\0')), (code, data)
        print('identical endpoint outputs', slots or 'RC2')
