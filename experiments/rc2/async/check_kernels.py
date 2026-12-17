"""Check the TOML driver and warm application state before timing requests."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json

from bench_kernels import FRAMEWORKS, HttpService, application, expected
from check_clients import payload
from lab import fetch, state, token


def check(name, slots, workers=1):
    capacity = workers * max(1, slots)
    with HttpService() as backend, application(backend, name, workers, slots) as (_, port, summary):
        start = state(port)
        assert start['opcache'] and start['slots'] == slots, start
        assert start['session_api'] == (slots == 0) and start['header_api'] == (slots == 0)
        assert fetch(port, '/bench/json') == (200, expected(name, 'json'))

        def verify(i):
            label, body = payload(i)
            digest = hashlib.sha256(body).hexdigest()
            marker = token(label, body)
            code, data = fetch(port, f'/bench/lookup?value={i}', body, label)
            assert code == 200, (i, code, data[:256])
            response = json.loads(data)
            result = response.pop('result')
            assert response == dict(framework=name, route='lookup', label=label, value=str(i), hash=digest)
            row = result.pop('row')
            assert row['marker'] == marker and row['title'] == f'item-{int(marker[:2], 16)}'
            boot = result.pop('boot')
            assert result == dict(key=marker, label=label, query=f'value={i}', hash=digest)
            return boot

        count = 1024 if slots else 8
        if slots:
            backend.gate_keys = {token(*payload(i)) for i in range(capacity)}
        with ThreadPoolExecutor(max(32, capacity)) as pool:
            first = Counter(pool.map(verify, range(capacity)))
            assert sorted(first.values()) == [max(slots, 1)] * workers, first
            assert start['boot'] in first
            rest = Counter(pool.map(verify, range(capacity, count)))
            assert rest.keys() <= first.keys()
        assert backend.peak == capacity and backend.requests == count
        after = state(port)
        assert after['boot'] in first
        if workers == 1:
            assert after['kernel_calls'] == count + 1
        assert fetch(port, '/bench/json') == (200, expected(name, 'json'))
    if slots:
        assert all(w['peak'] == slots for w in summary['workers'])
        assert summary['served'] == count + 5, summary
    print(name, workers, 'workers, slots each', slots, 'verified per boot', sorted((first+rest).values()),
          'peak HTTP', backend.peak, flush=True)


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    for framework in FRAMEWORKS:
        for workers, slots in [(1, 0), (1, 20), (2, 10), (4, 5), (4, 20)]:
            check(framework, slots, workers)
