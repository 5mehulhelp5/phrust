"""Verify PHP startup configuration through the embedded HTTP server."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

from production import BINARY, get, server

PROBE = r"""
echo json_encode([
    'pool' => $pool ?? 'default',
    'main' => php_ini_loaded_file(),
    'scanned' => php_ini_scanned_files(),
    'memory' => ini_get('memory_limit'),
    'upload' => ini_get('upload_max_filesize'),
    'post' => ini_get('post_max_size'),
    'precision' => ini_get('precision'),
    'enabled' => ini_get('html_errors'),
    'disabled' => ini_get('display_errors'),
    'session' => ini_get('session.gc_maxlifetime'),
    'literal' => ini_get('user_agent'),
    'fraction' => get_cfg_var('fixture.fraction'),
    'empty' => get_cfg_var('fixture.empty'),
    'reserved' => get_cfg_var('fixture.reserved'),
]);
"""
LITERAL = ' café "quoted"; # = \\path\\ ${PHRUST_INI_TEST} $1 \\'


def read(port, path="/"):
    status, body = get(port, path)
    assert status == 200, (status, body)
    return json.loads(body)


def settings(directory, worker, options):
    config = directory / "phrust.toml"
    primary = directory / "custom PHP.ini"
    primary.write_text("memory_limit=112M\nupload_max_filesize=25M\npost_max_size=26M\nprecision=8\n")
    config.write_text("""[php]
ini_file = "custom PHP.ini"
ini = "memory_limit=224M\\nprecision=9"
[php.directives]
memory_limit = "384M"
html_errors = true
display_errors = false
"session.gc_maxlifetime" = 7200
"fixture.fraction" = 2.5
"fixture.reserved" = "off"
"fixture.empty" = ""
""" + "user_agent = " + json.dumps(LITERAL, ensure_ascii=False) + "\n")
    with server(PROBE, worker, ["--config", config, *options]) as (port, _, root, _):
        result = read(port)
        assert result == {
            "pool": "default", "main": str(primary), "scanned": str(directory / "scan/10-base.ini") + "\n",
            "memory": "384M", "upload": "25M", "post": "32M", "precision": "9",
            "enabled": "1", "disabled": "0", "session": "7200", "literal": LITERAL,
            "fraction": "2.5", "empty": "", "reserved": "off",
        }, result
        # The main file is read at PHP startup. Per-directory overrides still
        # apply at request time, and are undone when the file disappears.
        primary.write_text("upload_max_filesize=6M\n")
        override = root / ".user.ini"
        override.write_text("memory_limit=320M\n")
        assert read(port) == dict(result, memory="320M")
        override.unlink()
        assert read(port) == result


def selection(directory, options):
    config = directory / "phrust.toml"
    config.write_text('[php]\nini_file="missing.ini"\n[php.directives]\nprecision=12\n')
    chosen = directory / "command line.ini"
    chosen.write_text("memory_limit=304M\n")
    relative = os.path.relpath(chosen)
    with server(PROBE, True, ["--config", config, "--php-ini", relative, *options]) as (port, _, _, _):
        result = read(port)
        assert result["main"] == str(chosen) and result["precision"] == "12", result
    # Without a supplied file the PHP installation and PHPRC keep working.
    config.write_text('[php]\nini="memory_limit=144M"\n')
    with server(PROBE, True, ["--config", config, *options]) as (port, _, _, _):
        result = read(port)
        assert result["main"] == str(directory / "env.ini") and result["memory"] == "144M", result
    with server(PROBE, True, ["--php-ini", chosen, *options]) as (port, _, _, _):
        result = read(port)
        assert result["main"] == str(chosen) and result["memory"] == "304M", result


def lazy_globals(directory, options):
    config = directory / "globals.toml"
    handler = """
        global $count;
        $count ??= 0;
        echo json_encode([++$count, ini_get('auto_globals_jit'), $_SERVER['REQUEST_URI'],
                          $_REQUEST, $_ENV['PHRUST_INI_TEST']]);
        $_ENV['PHRUST_INI_TEST'] = 'changed';
    """
    for settings in ('ini = "auto_globals_jit=1"\n[php.directives]', '[php.directives]\nauto_globals_jit = true'):
        config.write_text(f"""[php]
{settings}
variables_order = "EGPCS"
request_order = "GP"
""")
        with server(handler, True, ["--config", config, *options]) as (port, _, _, _):
            assert read(port, "/?a=9") == [1, "1", "/?a=9", {"a": "9"}, "expanded"]
            assert read(port, "/?b=12") == [2, "1", "/?b=12", {"b": "12"}, "expanded"]
            assert read(port) == [3, "1", "/", [], "expanded"]


def fork_execution_timer(directory):
    # Both builds support forked children. ZTS uses a kernel timer that is
    # local to the PHP thread and must be recreated in the child.
    config = directory / "fork-timer.toml"
    config.write_text("[php.directives]\nmax_execution_time=1\nmax_input_time=-1\n")
    handler = """
        if (isset($_GET['slow'])) {
            $end = microtime(true) + 4;
            while (microtime(true) < $end) {}
        }
        echo json_encode([getmypid(), ini_get('max_execution_time')]);
    """
    args = ["--config", config, "--mode", "fork-per-request", "--requests-per-child", "0"]
    with server(handler, options=args) as (port, _, root, _):
        overlay = root / ".user.ini"
        overlay.write_text("max_execution_time=2\n")
        pid, limit = read(port)
        assert limit == "2"
        overlay.unlink()
        assert read(port) == [pid, "1"]
        time.sleep(1.3)
        assert read(port) == [pid, "1"]
        assert get(port, "/?slow", timeout=6)[0] == 500
        assert "Maximum execution time" in (root / "server.log").read_text()
        replacement, limit = read(port)
        assert replacement != pid and limit == "1"


def session_handler(directory, options):
    config = directory / "phrust.toml"
    config.write_text("""[php.directives]
"session.save_handler" = "phrust"
"session.gc_maxlifetime" = 3600
"session.use_strict_mode" = true
[store]
""" + ('backend="memory"' if options else f'backend="lmdb"\npath="{directory}/store"'))
    code = """session_start();
    echo json_encode([session_module_name(), ini_get('session.gc_maxlifetime'), ini_get('session.use_strict_mode')]);"""
    with server(code, True, ["--config", config, *options]) as (port, _, _, _):
        assert read(port) == ["phrust", "3600", "1"]


def pools(directory):
    config = directory / "phrust.toml"
    primary = directory / "pools.ini"
    primary.write_text("upload_max_filesize=27M\n")
    route = directory / "route.php"
    route.write_text("<?php while (phrust_handle_request(static function () { $pool = 'route';" + PROBE + "})) {}")
    config.write_text(f"""[php]
ini_file = "{primary}"
[php.directives]
memory_limit = "240M"
[pool]
fallback_children = 1
[[pool.route]]
prefix = "/api"
children = 1
worker = "{route}"
[[routing.fallback]]
prefix = "/media/"
script = "asset.php"
""")
    with server(PROBE, True, ["--config", config]) as (port, _, root, _):
        (root / "asset.php").write_text("<?php $pool = 'fallback';" + PROBE)
        for path, pool in [("/", "default"), ("/api", "route"), ("/media/generated.png", "fallback")]:
            result = read(port, path)
            assert result["pool"] == pool, result
            assert result["main"] == str(primary) and result["upload"] == "27M", result
            assert result["memory"] == "240M", result


def invalid(directory):
    config = directory / "invalid.toml"
    for body, message in [
        ('ini_file="absent.ini"', "absent.ini"),
        ('ini_file="."', "regular file"),
        ('[php.directives]\nopcache.enable=true', "Quote dotted keys"),
        ('[php.directives]\n"bad=name"="foo"', "bad=name"),
        ('[php.directives]\nprecision=[12]', "precision"),
        ('[php.directives]\nuser_agent="one\\ntwo"', "single-line"),
    ]:
        config.write_text('[php]\ndocroot="."\n' + body + "\n")
        result = subprocess.run([BINARY, "serve", "--config", config], capture_output=True, timeout=4)
        assert result.returncode == 2 and message in result.stderr.decode(), result


def malformed(directory, options):
    config = directory / "invalid.toml"
    worker = directory / "index.php"
    worker.write_text("<?php while (phrust_handle_request(static function () {})) {}")
    for kind in ("inline", "primary", "scan"):
        bad = directory / ("scan/bad.ini" if kind == "scan" else "bad.ini")
        bad.write_text("precision=7\nprecision=)\n")
        settings = {"primary": 'ini_file="bad.ini"', "inline": 'ini="precision=)"', "scan": ""}[kind]
        config.write_text(f"""[server]
listen="127.0.0.1:0"
[pool]
mode="worker"
children=1
[php]
docroot="{directory}"
worker="{worker}"
{settings}
""")
        try:
            result = subprocess.run([BINARY, "serve", "--config", config, *options],
                                    capture_output=True, timeout=6)
            assert result.returncode > 0 and b"invalid" in result.stderr and b"PHP INI" in result.stderr, result
        finally:
            bad.unlink()


def verify(in_process):
    with tempfile.TemporaryDirectory(prefix="phrust ini ") as d:
        directory = Path(d).resolve()
        primary = directory / "env.ini"
        primary.write_text("upload_max_filesize=2M\n")
        scan = directory / "scan"
        scan.mkdir()
        (scan / "10-base.ini").write_text("post_max_size=32M\nprecision=6\n")
        options = ["--in-process"] if in_process else []
        with patch.dict(os.environ, PHPRC=str(primary), PHP_INI_SCAN_DIR=str(scan), PHRUST_INI_TEST="expanded"):
            malformed(directory, options)
            settings(directory, True, options)
            selection(directory, options)
            lazy_globals(directory, options)
            fork_execution_timer(directory)
            session_handler(directory, options)
            if not in_process:
                settings(directory, False, [])
                settings(directory, False, ["--mode", "fork-per-request"])
                settings(directory, True, ["--preboot", "true"])
                settings(directory, True, ["--direct", "true"])
                pools(directory)
                invalid(directory)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    verify("--in-process" in sys.argv[2:])
    print("PHP startup configuration passed", flush=True)
