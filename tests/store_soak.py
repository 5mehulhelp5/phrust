"""Linux ZTS mixed workload. Usage: python3 tests/store_soak.py BINARY [SECONDS]."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
from pathlib import Path
import sys
import time

from in_process import HOST, fetch, server
from store import INI

SOURCE = r"""<?php
while (phrust_handle_request(static function () {
    if (isset($_GET['total'])) {
        echo phrust_cache_get('requests');
        return;
    }
    if (!session_start()) throw new Exception('start');
    $n = ($_SESSION['n'] ?? 0) + 1;
    $_SESSION['n'] = $n;
    $_SESSION['data'] ??= str_repeat('s', 8192);
    $id = session_id();
    $key = $id . '-' . ($n % 512);
    $payload = $id . str_repeat('v', 1024);
    if (!phrust_cache_set($key, $payload, 5)) throw new Exception('cache capacity');
    // Eviction between set and get is legal.
    $value = phrust_cache_get($key);
    if ($value !== null && $value !== $payload) throw new Exception('cache mismatch');
    phrust_cache_increment('requests');
    echo json_encode([$id, $n, strlen($_SESSION['data'])]);
})) {}
"""
CONFIG = """[store]
backend="memory"
cache_mib=2
session_mib=1
cache_eviction="earliest-expiry"
"""


def client(port, until):
    with_connection = http.client.HTTPConnection(HOST, port, timeout=8)
    sid = None
    count = 0
    try:
        while time.monotonic() < until:
            headers = {"Cookie": "PHPSESSID=" + sid} if sid else {}
            with_connection.request("GET", "/", headers=headers)
            response = with_connection.getresponse()
            body = response.read()
            assert response.status == 200, (response.status, body)
            current, n, size = json.loads(body)
            count += 1
            assert current and (sid is None or sid == current) and n == count and size == 8192
            sid = current
    finally:
        with_connection.close()
    return sid, count


def sample(proc, status):
    text = Path(f"/proc/{proc.pid}/smaps_rollup").read_text()
    anon = int(next(row.split()[1] for row in text.splitlines() if row.startswith("Pss_Anon:")))
    fds = len(list(Path(f"/proc/{proc.pid}/fd").iterdir()))
    metrics = dict(row.split() for row in fetch(status, "/metrics")[1].decode().splitlines()
                   if row and row[0] != "#")
    for table in ("cache", "sessions"):
        label = '{table="' + table + '"}'
        used = metrics["phrust_store_memory_bytes" + label]
        assert 0 < int(used) <= int(metrics["phrust_store_limit_bytes" + label])
        assert int(metrics["phrust_store_rejected_sets_total" + label]) == 0
    return dict(anon_kib=anon, fds=fds, requests=int(metrics["phrust_requests_total"]),
                evictions=int(metrics['phrust_store_evictions_total{table="cache"}']))


def run(seconds):
    assert seconds >= 10
    with server(4, limit=5000, source=SOURCE, ini=INI, extra=CONFIG) as (proc, port, status, _):
        start = time.monotonic()
        until = start + seconds
        first = None
        with ThreadPoolExecutor(max_workers=8) as pool:
            clients = [pool.submit(client, port, until) for _ in range(8)]
            while (remaining := until - time.monotonic()) > 0:
                time.sleep(min(remaining, max(2, min(30, seconds / 10))))
                for job in clients:
                    if job.done():
                        job.result()
                row = sample(proc, status)
                print(json.dumps(dict(seconds=round(time.monotonic() - start, 1), **row)), flush=True)
                if first is None and time.monotonic() - start >= min(60, seconds / 3):
                    first = row
                if first:
                    assert row["anon_kib"] - first["anon_kib"] < 16384, (first, row)
                    assert row["fds"] <= first["fds"] + 12, (first, row)
        rows = [job.result() for job in clients]
        assert len({sid for sid, _ in rows}) == 8
        total = sum(n for _, n in rows)
        assert fetch(port, "/?total")[:2] == (200, str(total).encode())
        assert int(sample(proc, status)["evictions"]) > 0
        assert fetch(status, "/ready")[0] == 200
        print(json.dumps(dict(passed=True, requests=total, seconds=seconds)), flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    run(int(sys.argv[2]) if len(sys.argv) > 2 else 120)
