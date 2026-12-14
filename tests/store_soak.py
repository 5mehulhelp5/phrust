"""Linux ZTS mixed workload. Run store_soak.py BINARY [SECONDS] [--requests-per-child N]."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import http.client
import json
from pathlib import Path
from threading import Event
import time

import in_process
from in_process import HOST, fetch
from store import INI

SOURCE = r"""<?php
$fresh = true;
$handler = static function () use (&$fresh) {
    if (isset($_GET['total'])) {
        echo json_encode([phrust_cache_get('requests'), phrust_cache_get('boots')]);
        return;
    }
    if ($fresh) {
        phrust_cache_increment('boots');
        $fresh = false;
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
};
while (phrust_handle_request($handler)) {}
"""
CONFIG = """[store]
backend="memory"
cache_mib=2
session_mib=1
cache_eviction="earliest-expiry"
"""


def client(port, until, stop):
    with_connection = http.client.HTTPConnection(HOST, port, timeout=8)
    sid = None
    count = 0
    try:
        while not stop.is_set() and time.monotonic() < until:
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
    memory = {line.split(':')[0]: int(line.split()[1])
              for line in text.splitlines() if line.endswith(" kB")}
    fds = len(list(Path(f"/proc/{proc.pid}/fd").iterdir()))
    code, raw, _ = fetch(status, "/metrics")
    assert code == 200
    metrics = dict(row.split() for row in raw.decode().splitlines()
                   if row and row[0] != "#")
    row = dict(anon_kib=memory["Pss_Anon"], pss_kib=memory["Pss"], rss_kib=memory["Rss"],
               swap_pss_kib=memory["SwapPss"], fds=fds, requests=int(metrics["phrust_requests_total"]),
               evictions=int(metrics['phrust_store_evictions_total{table="cache"}']))
    for metric in ("request_failures_total", "worker_timeouts_total", "queue_rejections_total"):
        row[metric] = int(metrics['phrust_' + metric + '{pool="default"}'])
        assert row[metric] == 0, (metric, row)
    for table in ("cache", "sessions"):
        label = '{table="' + table + '"}'
        for key in ("memory_bytes", "entries", "rejected_sets_total"):
            row[table + "_" + key] = int(metrics["phrust_store_" + key + label])
        assert 0 < row[table + "_memory_bytes"] <= int(metrics["phrust_store_limit_bytes" + label])
        assert row[table + "_rejected_sets_total"] == 0
    return row


def run(seconds, limit=5000):
    assert seconds >= 10 and limit >= 0
    workers = 4
    with in_process.server(workers, limit=limit, source=SOURCE, ini=INI, extra=CONFIG) as (proc, port, status, _):
        started = datetime.now(timezone.utc).isoformat()
        start = time.monotonic()
        until = start + seconds
        first = None
        stop = Event()
        with ThreadPoolExecutor(max_workers=8) as pool:
            clients = [pool.submit(client, port, until, stop) for _ in range(8)]
            try:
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
            finally:
                # Do not let the executor wait out an eight-hour run after a failed check.
                stop.set()
        rows = [job.result() for job in clients]
        assert len({sid for sid, _ in rows}) == 8
        total = sum(n for _, n in rows)
        code, raw, _ = fetch(port, "/?total")
        assert code == 200
        # The cache returns byte strings even for atomic counters.
        counter, boots = map(int, json.loads(raw))
        assert counter == total, (counter, total)
        if limit:
            assert (total + limit - 1) // limit <= boots <= total // limit + workers, (total, boots)
        else:
            assert boots == workers, boots
        final = sample(proc, status)
        assert final["requests"] == total + 1 and final["evictions"] > 0
        assert fetch(status, "/ready")[0] == 200
    # Report success only after the server has drained and exited cleanly.
    print(json.dumps(dict(passed=True, requests=total, seconds=seconds, started_utc=started,
                          requests_per_child=limit, boots=boots, evictions=final["evictions"],
                          clients=[n for _, n in rows])), flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", help="Path to the ZTS binary used by the shared test harness")
    parser.add_argument("seconds", nargs="?", type=int, default=120)
    parser.add_argument("--requests-per-child", type=int, default=5000, help="0 disables recycling")
    args = parser.parse_args()
    # The shared harness otherwise treats argv[1] as the binary, even if it is an option.
    in_process.BINARY = Path(args.binary).resolve()
    run(args.seconds, args.requests_per_child)
