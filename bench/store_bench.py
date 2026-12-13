"""Loopback HTTP workloads for PHP sessions and warm 1 KiB cache hits.

Run from the checkout root. See docs/shared-store.md for environment variables.
"""
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import secrets
from statistics import median
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path("tests").resolve()))
from in_process import HOST, fetch, ports, server  # noqa: E402

OHA = os.getenv("OHA", "bench/bin/oha")
CLIENT = os.getenv("CLIENT", "8-19")
OUT = Path(os.getenv("OUTPUT", "target/store-benchmark"))
SECONDS = int(os.getenv("SECONDS_PER_RUN", "5"))
ROUNDS = int(os.getenv("ROUNDS", "3"))
REDIS = int(os.getenv("PHRUST_BENCH_REDIS_PORT", "0"))
FRANKEN = os.getenv("FRANKENPHP")
CACHE_KEY = "phrust-benchmark-" + secrets.token_hex(8)
PAYLOAD = r"""<?php
$payload = str_repeat('v', 1024);
$key = 'CACHE_KEY';
$redis = null;
BOOT
$handler = static function () use ($key, $redis) {
    ACTION
};
if (function_exists('frankenphp_handle_request')) {
    while (frankenphp_handle_request($handler)) {}
} else {
    while (phrust_handle_request($handler)) {}
}
"""
SESSION = r"""
    session_id('bench-' . $_GET['i']);
    if (!session_start()) throw new Exception('start');
    if (isset($_GET['check'])) {
        $count = $_SESSION['visits'] ?? 0;
        session_abort();
        echo $count;
        return;
    }
    $_SESSION['visits'] = ($_SESSION['visits'] ?? 0) + 1;
    session_write_close();
    echo 'ok';
"""
HIT = r"""
    $value = READ;
    if (strlen($value) !== 1024 || $value[1023] !== 'v') {
        http_response_code(500);
        return;
    }
    echo 'ok';
"""


def source(boot="", action=SESSION):
    return PAYLOAD.replace("CACHE_KEY", CACHE_KEY).replace("BOOT", boot).replace("ACTION", action)


@contextmanager
def frankenphp(root, ini, worker=None, workers=4):
    port, _ = ports()
    script = root / "index.php"
    script.write_text(worker or source())
    cfg = root / "Caddyfile"
    cfg.write_text(f"""{{
    auto_https off
    admin off
    frankenphp {{
        num_threads {workers + 1}
        worker {{
            file {script}
            num {workers}
        }}
    }}
}}
:{port} {{
    bind {HOST}
    root {root}
    rewrite * /index.php
    php
}}
""")
    (root / "store.ini").write_text(ini)
    env = dict(os.environ, PHP_INI_SCAN_DIR=os.getenv("FRANKEN_INI_SCAN_DIR", "") + ":" + str(root))
    with subprocess.Popen([FRANKEN, "run", "--config", cfg], env=env) as proc:
        try:
            for _ in range(250):
                assert proc.poll() is None
                try:
                    if fetch(port, "/?i=001")[0] == 200:
                        break
                except OSError:
                    pass
                time.sleep(.02)
            else:
                raise RuntimeError("FrankenPHP did not become ready")
            yield port
        finally:
            proc.terminate()
            proc.wait(10)


def launch(stack, root):
    services = {}
    memory = '[store]\nbackend="memory"\n'

    def start(name, script, ini="", extra=""):
        _, port, _, _ = stack.enter_context(server(4, source=script, ini=ini, extra=extra))
        services[name] = port

    for key in ["files", "memory", "lmdb"]:
        extra = {"files": "", "memory": memory, "lmdb": f'[store]\nbackend="lmdb"\npath="{root}/sessions"\n'}[key]
        ini = f"session.save_path={root}\nsession.gc_probability=0\nsession.use_strict_mode=0\n"
        ini += "session.save_handler=" + ("files" if key == "files" else "phrust") + "\n"
        start("session-" + key, source(), ini, extra)
        if key == "files" and FRANKEN:
            other = root / "franken"
            other.mkdir()
            services["session-franken-files"] = stack.enter_context(frankenphp(other, ini.replace(str(root), str(other))))
    for key in ["memory", "lmdb"]:
        extra = memory if key == "memory" else f'[store]\nbackend="lmdb"\npath="{root}/hits"\n'
        start("hit-" + key, source("phrust_cache_set($key, $payload, 3600);",
                                  HIT.replace("READ", "phrust_cache_get($key)")), extra=extra)
    if os.getenv("PHRUST_BENCH_APCU"):
        start("hit-apcu", source("apcu_store($key, $payload, 3600);",
                                 HIT.replace("READ", "apcu_fetch($key)")))
    if REDIS:
        boot = f"$redis = new Redis(); $redis->connect('127.0.0.1', {REDIS}); $redis->setex($key, 3600, $payload);"
        start("hit-redis", source(boot, HIT.replace("READ", "$redis->get($key)")))
    return services


def sample(name, port, label, seconds):
    url = f"http://{HOST}:{port}/"
    command = ["taskset", "-c", CLIENT, OHA, "--no-tui", "--output-format", "json",
               "-z", f"{seconds}s", "-w", "-c", "64", "-t", "10s", "-r", "0",
               "--disable-compression", "--http-version", "1.1"]
    if name.startswith("session-"):
        command.append("--rand-regex-url")
        url += r"\?i=[0-9]{3}"
    raw = subprocess.check_output(command + [url], timeout=seconds + 20)
    (OUT / f"{name}-{label}.json").write_bytes(raw)
    result = json.loads(raw)
    assert set(result["statusCodeDistribution"]) == {"200"} and not result["errorDistribution"], name
    count = result["statusCodeDistribution"]["200"]
    summary = result["summary"]
    assert summary["successRate"] == 1 and count * 2 == summary["totalData"], (name, summary)
    print(label, name, round(summary["requestsPerSec"]), flush=True)
    return dict(name=name, label=label, rps=summary["requestsPerSec"], n=count,
                p95=1000 * result["latencyPercentiles"]["p95"])


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        services = launch(stack, root)
        names = list(services)
        for name, port in services.items():
            assert fetch(port, "/?i=001")[:2] == (200, b"ok"), name
            sample(name, port, "warm", 2)
            if name.startswith("session-"):
                # All 1,000 synthetic sessions should persist across workers.
                for i in [0, 249, 511, 788, 999]:
                    status, raw, _ = fetch(port, f"/?i={i:03d}&check=1")
                    assert status == 200 and int(raw) > 0, (name, i, raw)
        rows = []
        for i in range(ROUNDS):
            offset = i % len(names)
            for name in names[offset:] + names[:offset]:
                rows.append(sample(name, services[name], f"round{i+1}", SECONDS))
                (OUT / "rows.json").write_text(json.dumps(rows, indent=2))
        for name in names:
            print(name, "median", round(median(r["rps"] for r in rows if r["name"] == name)))


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    main()
