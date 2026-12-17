"""Four AMPHP workers: admission under load, disconnects, drain and idle wakeups."""
from concurrent.futures import ThreadPoolExecutor
import json
import socket
import time

from fixture import HttpService
from check_clients import saturated_timeouts
from lab import HOST, HELLO, fetch, serve, state, token
from bench import ticks


def wait_for_active(backend, count):
    until = time.monotonic() + .3
    while backend.active < count and time.monotonic() < until:
        time.sleep(.002)
    assert backend.active == count, (backend.active, count)


def check():
    workers = 4
    slots = 5
    width = workers * slots
    with HttpService() as backend, serve(backend, slots, workers=workers, driver='amp',
                                          configured=True) as (proc, port, summary), \
            ThreadPoolExecutor(width + 4) as pool:
        # A burst held at the HTTP fixture has to fill every interpreter
        # before any of the calls can finish.
        labels = [f'warm-{i}' for i in range(width)]
        backend.gate_keys = {token(label) for label in labels}

        def warm(label):
            code, data = fetch(port, '/http', label=label)
            result = json.loads(data)
            assert code == 200 and result['key'] == token(label)
            return result['boot']

        warmed = list(pool.map(warm, labels))
        boots = set(warmed)
        assert len(boots) == workers and all(warmed.count(b) == slots for b in boots)
        baseline = ticks(proc.pid)
        time.sleep(.4)
        assert ticks(proc.pid) - baseline < 5
        saturated_timeouts(backend, pool, port, width)
        time.sleep(.35)

        # A disconnected sender must not prevent admission after the other
        # loops consume their queued wakeups.
        backend.delays[token('gone')] = .15
        with socket.create_connection((HOST, port), timeout=1) as client:
            client.sendall(b'GET /http HTTP/1.1\r\nHost: localhost\r\nX-Probe: gone\r\n\r\n')
            wait_for_active(backend, 1)
        assert fetch(port, '/read') == (200, HELLO)
        time.sleep(.18)
        assert {state(port)['boot'] for _ in range(32)} == boots

        # Terminate with every worker full. All HTTP calls must finish the
        # following SQL operation and send the correct response before exit.
        backend.delays[token('drain')] = .35
        draining = [pool.submit(fetch, port, '/combined', None, 'drain') for _ in range(width)]
        wait_for_active(backend, width)
        proc.terminate()
        completed = []
        for f in draining:
            code, data = f.result()
            result = json.loads(data)
            assert code == 200 and result['row']['marker'] == token('drain')
            completed.append(result['boot'])
        assert set(completed) == boots
        assert all(completed.count(boot) == slots for boot in boots)
        assert proc.wait(5) == 0
    assert all(w['peak'] == slots for w in summary['workers'])
    print('All four loops handled timeouts and drained five replies each', summary)


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    check()
