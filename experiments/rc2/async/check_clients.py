"""Integration and request ownership checks against the disposable services."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import socket
import time

from fixture import HttpService
from lab import HELLO, HOST, fetch, serve, state, token
from bench import ticks


def payload(i):
    return f'order-{i}', bytes(range(256)) + b'\0' + str(i).encode()


def probe(port, boot, i, path):
    label, body = payload(i)
    key = token(label, body)
    query = f'value={i}&tag=a%2Bb'
    code, data = fetch(port, f'/{path}?{query}', body, label)
    assert code == 200, (i, path, code, data)
    reply = json.loads(data)
    row = reply.pop('row')
    assert reply == dict(boot=boot, key=key, label=label, query=query,
                         hash=hashlib.sha256(body).hexdigest()), (i, reply)
    if path == 'http':
        assert row is None
    else:
        assert row['marker'] == key and row['title'] == f'item-{int(key[:2], 16)}', row
        if path == 'sql':
            assert row['waited'] == 0
    return row


def simultaneous(rows):
    # A successful delayed statement ran for at least 20 ms. Count distinct
    # connections whose server-side start timestamps share one such interval.
    return max(len({r['link'] for r in rows if 0 <= t['started'] - r['started'] < 20000})
               for t in rows)


def saturated_timeouts(backend, pool, port, slots):
    # All slots are taken when the next two jobs arrive. No further client
    # activity should be necessary to resume admission after the deadlines.
    backend.delays[token('stalled')] = .8
    pending = [pool.submit(fetch, port, '/http', None, 'stalled') for _ in range(slots)]
    until = time.monotonic() + .4
    while backend.active < slots and time.monotonic() < until:
        time.sleep(.002)
    assert backend.active == slots, backend.active
    rejected = pool.submit(fetch, port, '/combined', b'x' * 65537)
    queued = pool.submit(fetch, port, '/read')
    time.sleep(.02)
    assert not queued.done() and not rejected.done()
    assert [f.result()[0] for f in pending] == [504] * slots
    assert rejected.result()[0] == 413
    assert queued.result() == (200, HELLO)
    print('All slots timed out, rejected oversized input and resumed queued work')


def test():
    slots = 20
    with HttpService() as backend, serve(backend, slots, driver='amp') as (proc, port, summary), \
            ThreadPoolExecutor(40) as pool:
        initial = state(port)
        boot = initial['boot']
        assert initial['pid'] == proc.pid and not initial['session_api'] and not initial['header_api']
        assert fetch(port, '/missing')[0] == 404
        assert fetch(port, '/combined', b'x' * 65537)[0] == 413
        backend.gate_keys = {token(*payload(i)) for i in range(slots)}
        list(pool.map(lambda i: probe(port, boot, i, 'combined'), range(slots)))
        assert len(backend.gate) == backend.peak == slots
        print('20 HTTP calls gated and released in reverse, followed by verified SQL reads')

        def batch(i):
            return probe(port, boot, i, 'sql')

        peak = max(simultaneous(list(pool.map(batch, range(start, start + slots))))
                   for start in range(slots, 4 * slots, slots))
        assert peak >= 2, peak
        print(peak, 'simultaneous SQL statements on distinct MariaDB connections')

        # One client leaves while its handler is waiting for an HTTP reply.
        backend.delays[token('slow')] = .25
        backend.started.clear()
        with socket.create_connection((HOST, port), timeout=1) as client:
            client.sendall(b'GET /combined HTTP/1.1\r\nHost: localhost\r\nX-Probe: slow\r\n\r\n')
            assert backend.started.wait(1)

        paths = ('http', 'sql', 'read', 'combined')
        def mixed(i):
            return probe(port, boot, i, paths[i % len(paths)])

        list(pool.map(mixed, range(4 * slots, 1024)))
        middle = state(port)
        list(pool.map(mixed, range(1024, 2048)))
        after = state(port)
        assert after['boot'] == boot and after['sql_idle'] == after['sql_open'] <= slots
        assert 0 < after['http_open'] <= slots
        assert after['heap'] < middle['heap'] + 512 * 1024, (middle, after)
        print('2048 unique requests verified', after)

        backend.failures.add(token('failure'))
        assert fetch(port, '/http', label='failure')[0] == 502
        backend.delays[token('timeout')] = .8
        backend.started.clear()
        slow = pool.submit(fetch, port, '/http', None, 'timeout')
        assert backend.started.wait(1)
        sql = pool.submit(fetch, port, '/sql-timeout')
        assert fetch(port, '/read') == (200, HELLO) and not slow.done()
        assert slow.result()[0] == sql.result()[0] == 504
        assert fetch(port, '/combined') == (200, HELLO)
        assert state(port)['boot'] == boot
        print('HTTP 503, HTTP timeout, SQL deadline and client disconnect contained')

        before = ticks(proc.pid)
        time.sleep(.4)
        assert ticks(proc.pid) - before < 5, 'Unexpected CPU activity on idle queue'
        saturated_timeouts(backend, pool, port, slots)
        assert state(port)['boot'] == boot
        time.sleep(.35)  # Let the fixture finish its late replies to the closed sockets.
        backend.started.clear()
        drain = pool.submit(fetch, port, '/combined', None, 'slow')
        assert backend.started.wait(1)
        proc.terminate()
        assert drain.result()[0] == 200 and proc.wait(5) == 0
    assert summary['peak'] == slots
    print('Graceful drain', summary)

    for slots in [0, 1, 4, 32]:
        with HttpService() as backend, serve(backend, slots, driver='amp') as (_, port, _):
            for path in paths:
                assert fetch(port, '/' + path) == (200, HELLO)
            boot = state(port)['boot']
            probe(port, boot, 101, 'combined')
        print('Matched responses for', slots or 'RC2')


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    test()
