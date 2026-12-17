"""Optional framework component tests with the existing Composer fixtures."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json

from fixture import HttpService
from lab import fetch, serve, state, token
from check_clients import payload


def test(name):
    with HttpService() as backend, serve(backend, 20, driver='amp', framework=name) as (_, port, stats):
        boot = state(port)['boot']

        def verify(i):
            label, body = payload(i)
            digest = hashlib.sha256(body).hexdigest()
            key = token(label, body)
            code, data = fetch(port, f'/orders/{i}?value={i}', body, label)
            assert code == 200, (name, i, code, data)
            reply = json.loads(data)
            result = reply.pop('result')
            assert reply == dict(id=str(i), header=label, query=str(i), hash=digest), reply
            row = result.pop('row')
            assert result == dict(boot=boot, key=key, label=label, query=f'value={i}', hash=digest)
            assert row['marker'] == key and row['title'] == f'item-{int(key[:2], 16)}'

        verify(9999)
        backend.gate_keys = {token(*payload(i)) for i in range(20)}
        with ThreadPoolExecutor(32) as pool:
            list(pool.map(verify, range(20)))
            assert len(backend.gate) == 20
            list(pool.map(verify, range(20, 1024)))
        end = state(port)
        assert end['boot'] == boot and end['sql_open'] == end['sql_idle']
        assert backend.peak == 20 and backend.requests == 1025
    assert stats['peak'] == 20
    print(name, '1024 unique route bindings, body hashes and SQL markers passed', stats, end)


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    for framework in ('symfony', 'laravel'):
        test(framework)
