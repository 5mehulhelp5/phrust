"""Run with python3 tests/store.py path/to/zts/phrust."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
from pathlib import Path
import subprocess
import tempfile
import time

from in_process import BINARY, HOST, fetch, ports, server

WORKER = r"""<?php
$boot = bin2hex(random_bytes(6));
while (phrust_handle_request(static function () use ($boot) {
    header('X-Worker: ' . $boot);
    $mode = $_GET['mode'] ?? 'count';
    if ($mode === 'auto' && session_status() !== PHP_SESSION_ACTIVE) {
        throw new Exception('auto-start did not run');
    }
    if ($mode === 'idle') {
        echo json_encode([isset($_SESSION), session_id(), session_status()]);
        return;
    }
    if ($mode === 'cache') {
        phrust_cache_set("foo\0x", "a\0b", 1);
        echo bin2hex(phrust_cache_get("foo\0x"));
        return;
    }
    if ($mode === 'expired') {
        echo phrust_cache_get("foo\0x") ?? 'missing';
        return;
    }
    if ($mode === 'clear') {
        echo (int) phrust_cache_clear();
        return;
    }
    if ($mode === 'manual') {
        $_SESSION = ['count' => 999];
        return;
    }
    if ($mode === 'framework') {
        $n = 1 + (int) phrust_session_read('app');
        usleep(1000);
        if (!phrust_session_write('app', (string)$n, 60)) throw new Exception('write');
        echo $n;
        return;
    }
    if ($mode === 'throw') {
        phrust_session_read('app');
        throw new RuntimeException('fixture');
    }
    if (session_status() !== PHP_SESSION_ACTIVE && !session_start(['read_and_close' => $mode === 'read'])) {
        throw new Exception('start failed');
    }
    $n = ($_SESSION['count'] ?? 0) + 1;
    if ($mode === 'parallel') usleep(2000);
    $_SESSION['count'] = $n;
    if ($mode === 'spin') { while (true) {} }
    if ($mode === 'large') $_SESSION['large'] = str_repeat('x', 2 << 20);
    if ($mode === 'rotate') session_regenerate_id(true);
    $id = session_id();
    if ($mode === 'abort') session_abort();
    if ($mode === 'close') session_write_close();
    if ($mode === 'destroy') session_destroy();
    $cache = $mode === 'parallel' ? phrust_cache_increment("count") : 0;
    echo json_encode([$id, $n, session_module_name(), $cache, getmypid()]);
})) {}
"""

INI = "session.save_handler=phrust\nsession.use_strict_mode=1\nsession.gc_maxlifetime=60\n"
MEMORY = '[store]\nbackend="memory"\nsession_mib=1\n'


def request(port, mode, sid=""):
    headers = {"Cookie": "PHPSESSID=" + sid} if sid else {}
    code, body, _ = fetch(port, "/?mode=" + mode, headers=headers)
    assert code == 200, (mode, code, body)
    return json.loads(body) if body.startswith(b"[") else body


def lifecycle(ini, extra, handler, source=WORKER):
    with server(1, source=source, ini=ini, extra=extra) as (_, port, _, _):
        exercise_lifecycle(port, handler)


def exercise_lifecycle(port, handler):
    for mode in ("count", "close", "abort", "read", "manual"):
        request(port, mode)
        assert request(port, "idle") == [False, "", 1], mode
    sid, n, name, *_ = request(port, "count")
    assert n == 1 and name == handler, (n, name)
    assert request(port, "count")[0] != sid
    assert request(port, "abort", sid)[1] == 2
    assert request(port, "read", sid)[1] == 2
    new, n, *_ = request(port, "rotate", sid)
    assert new != sid and n == 2
    assert request(port, "count", sid)[1] == 1
    assert request(port, "destroy", new)[1] == 3
    assert request(port, "count", new)[1] == 1


def concurrency(extra, in_process):
    with server(4, limit=15, source=WORKER, ini=INI, extra=extra, in_process=in_process) as (_, port, _, _):
        sid = request(port, "count")[0]
        with ThreadPoolExecutor(max_workers=8) as pool:
            rows = list(pool.map(lambda _: request(port, "parallel", sid), range(72)))
            assert sorted(r[1] for r in rows) == list(range(2, 74)), rows
            assert sorted(r[3] for r in rows) == list(range(1, 73))
            assert all(r[0] == sid and r[2] == "phrust" for r in rows)
            assert (len({r[4] for r in rows}) == 1) == in_process
            counts = list(pool.map(lambda _: int(request(port, "framework")), range(32)))
            assert sorted(counts) == list(range(1, 33))
        assert request(port, "clear") == b"1"
        assert request(port, "count", sid)[1] == 74
        assert request(port, "cache") == b"610062"
        assert fetch(port, "/?mode=throw")[0] == 500
        assert request(port, "framework") == b"33"
        return sid


def bad_config(directory):
    root = Path(directory)
    script = root / "index.php"
    script.write_text(WORKER)
    config = root / "phrust.toml"
    for in_process, extra, message in [
        ("true", "", b"requires [store]"),
        ("false", MEMORY, b"memory requires pool.in_process"),
        ("true", '[store]\nbackend="lmdb"\npath="relative"', b"absolute path"),
    ]:
        port, _ = ports()
        config.write_text(f"""
[server]
listen = "{HOST}:{port}"
[php]
ini = "session.save_handler=phrust"
worker = "{script}"
docroot = "{root}"
[pool]
mode = "worker"
in_process = {in_process}
children = 1
{extra}
""")
        result = subprocess.run([BINARY, "serve", "--config", config], capture_output=True, timeout=5)
        assert result.returncode != 0 and message in result.stderr, result


def memory_plateau():
    # Keep one VM, one 8 KiB session and one overwritten cache entry alive.
    source = r"""<?php
$boot = bin2hex(random_bytes(6));
while (phrust_handle_request(static function () use ($boot) {
    header('X-Worker: ' . $boot);
    session_start();
    $_SESSION['value'] ??= str_repeat('x', 8192);
    $_SESSION['count'] = ($_SESSION['count'] ?? 0) + 1;
    if (!phrust_cache_set('same', $_SESSION['value'], 60)) throw new Exception('capacity');
    echo json_encode([session_id(), $_SESSION['count'], strlen(phrust_cache_get('same')),
                      memory_get_usage(), count(get_resources())]);
})) {}
"""
    with server(1, source=source, ini=INI, extra=MEMORY) as (proc, port, _, _):
        snapshots, boots = [], set()
        headers = {}
        conn = http.client.HTTPConnection(HOST, port, timeout=5)
        try:
            for i in range(1, 4201):
                conn.request('GET', '/', headers=headers)
                response = conn.getresponse()
                boots.add(response.getheader('X-Worker'))
                assert response.status == 200
                sid, count, size, heap, resources = json.loads(response.read())
                assert count == i and size == 8192
                headers = {'Cookie': 'PHPSESSID=' + sid}
                if i in (200, 4200):
                    rollup = Path(f"/proc/{proc.pid}/smaps_rollup").read_text()
                    anon = int(next(row.split()[1] for row in rollup.splitlines()
                                    if row.startswith('Pss_Anon:')))
                    snapshots.append((heap, resources, anon))
        finally:
            conn.close()
        assert len(boots) == 1 and None not in boots
        before, after = snapshots
        assert after[0] - before[0] < 65536, snapshots
        assert after[1] == before[1], snapshots
        # A retained payload per request would cost at least 32 MiB.
        assert after[2] - before[2] < 4096, snapshots
        print("memory plateau passed (heap bytes, resources, anonymous KiB)", snapshots, flush=True)


def lmdb_expiry_recovery(directory):
    # Fill a real map with small records. Allocation depends on how the
    # expiry keys sort, so check writes throughout reclamation and afterwards.
    php = r"""<?php
    while (phrust_handle_request(static function () {
        if (isset($_GET['fill'])) {
            if (!phrust_cache_set('live', 'keep', 0)) throw new Exception('control');
            $value = str_repeat('x', 500);
            for ($i = 0; $i < 3000; ++$i) {
                if (!phrust_cache_set('key'.$i, $value, 4)) break;
            }
            echo $i;
            return;
        }
        echo json_encode([phrust_cache_get('key0'), phrust_cache_get('live'),
                          phrust_cache_set('small', 'ok', 10)]);
    })) {}
    """
    config = f'[store]\nbackend="lmdb"\ncache_mib=1\npath="{directory}/capacity"\n'
    with server(1, source=php, extra=config, in_process=False, deadline=10) as (_, port, _, _):
        code, count, _ = fetch(port, '/?fill')
        assert code == 200 and 0 < int(count) < 3000, (code, count)
        time.sleep(4.1)
        for i in range(80):
            code, data, _ = fetch(port, '/')
            assert code == 200 and json.loads(data) == [None, 'keep', True], (i, code, data)
    print("LMDB expiry recovery and live entries passed", flush=True)


def check():
    with tempfile.TemporaryDirectory() as directory:
        bad_config(directory)
        lifecycle("session.save_path=" + directory, "", "files")
        lifecycle(INI, MEMORY, "phrust")
        custom = WORKER.replace("$boot =", "session_set_save_handler(new SessionHandler(), false);\n$boot =")
        lifecycle(INI, MEMORY, "user", custom)
        print("session lifecycle passed", flush=True)
        with server(1, source=WORKER, ini=INI + "session.auto_start=1\n", extra=MEMORY) as (_, port, _, _):
            first = request(port, "auto")
            assert request(port, "auto", first[0])[1] == 2
            assert request(port, "auto")[1] == 1
        with server(1, source=WORKER, ini=INI.replace("=60", "=1"), extra=MEMORY) as (_, port, _, _):
            sid = request(port, "count")[0]
            assert request(port, "cache") == b"610062"
            time.sleep(1.05)
            assert request(port, "expired") == b"missing"
            assert request(port, "count", sid)[0] != sid
            assert fetch(port, "/?mode=large")[0] == 500
        print("expiry, auto-start and capacity passed", flush=True)
        with server(1, deadline=1, source=WORKER, ini=INI, extra=MEMORY) as (_, port, status, _):
            sid = request(port, "count")[0]
            assert fetch(port, "/?mode=spin", headers={"Cookie": "PHPSESSID=" + sid})[0] == 504
            assert request(port, "count", sid)[:2] == [sid, 2]
            assert fetch(port, "/?mode=large")[0] == 500
            metrics = fetch(status, "/metrics")[1].decode().splitlines()
            assert 'phrust_store_rejected_sets_total{table="sessions"} 1' in metrics
        print("deadline session abort and capacity metrics passed", flush=True)
        memory_plateau()
        concurrency(MEMORY, True)
        print("memory concurrency and recycling passed", flush=True)
        path = Path(directory) / "shared"
        disk = f'[store]\nbackend="lmdb"\npath="{path}"\n'
        sid = concurrency(disk, False)
        with server(1, source=WORKER, ini=INI, extra=disk, in_process=False) as (_, _, status, _):
            assert b'phrust_store_lmdb_file_bytes{table="sessions"} ' in fetch(status, "/metrics")[1]
        with server(1, source=WORKER, ini=INI, extra=disk) as (_, port, _, _):
            assert request(port, "count", sid)[:2] == [sid, 75]
        print("LMDB process concurrency, recycling and restart passed", flush=True)
        lmdb_expiry_recovery(directory)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    check()
