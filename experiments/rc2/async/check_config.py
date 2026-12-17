"""Start the shipped TOML example under OPcache and toggle the same worker."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from lab import BIN, HOST, fetch


def run(config, enabled, slots, workers=1, idle=0):
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = sock.getsockname()[1]
    command = [BIN / 'phrust', 'serve', '--config', config]
    config.write_text(config.read_text().replace('127.0.0.1:8181', f'{HOST}:{port}'))
    proc = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        for _ in range(160):
            if proc.poll() is not None:
                raise RuntimeError('Worker stopped before startup')
            try:
                status, body = fetch(port, '/')
                assert status == 200 and json.loads(body) == dict(amphp=enabled, slots=slots), body
                break
            except OSError:
                time.sleep(.025)
        else:
            raise RuntimeError('Server did not start')
        if idle:
            time.sleep(idle)
            assert proc.poll() is None, 'PHP timer stopped the idle scheduler'
        with ThreadPoolExecutor(20) as pool:
            replies = list(pool.map(lambda _: fetch(port, '/wait'), range(40)))
            assert replies == [(200, body)] * 40
    finally:
        if proc.poll() is None:
            proc.terminate()
        try:
            _, errors = proc.communicate(timeout=6)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
        assert proc.returncode == 0 and b'Warning:' not in errors, (proc.returncode, errors[-1200:])
        if enabled:
            reports = [json.loads(line[5:]) for line in errors.splitlines() if line.startswith(b'php: {"served":')]
            assert len(reports) == workers and sum(r['served'] for r in reports) == 41, errors
            assert all(0 < r['peak'] <= slots for r in reports), reports
    print('demo OK', workers, 'workers', body.decode())


def check_early_exit(config):
    # One interpreter leaves its script while the other three are idle.
    # The failing thread must close the server and wake its peers for cleanup.
    wrapper = config.with_name('exit.php')
    demo = Path(__file__).with_name('demo.php').resolve()
    wrapper.write_text("""<?php
if (@fopen(__DIR__.'/first-worker', 'x')) {
    usleep(150000);
    return;
}
require """ + json.dumps(str(demo)) + ";\n")
    config.write_text(config.read_text().replace('experiments/rc2/async/demo.php', str(wrapper)))
    result = subprocess.run([BIN / 'phrust', 'serve', '--config', config], capture_output=True, timeout=5)
    assert result.returncode == 1 and b'PHP scheduler quit before drain' in result.stderr, result.stderr
    assert result.stderr.count(b'php: {"served":0,"peak":0}') == 3, result.stderr
    print('Early worker exit stopped the server and drained three idle workers')


def main():
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--stock', type=Path, help='Also verify a build without --features amphp')
    stock = parser.parse_args().stock
    template = Path(__file__).with_name('phrust.toml').read_text()
    # Force OPcache compilation even if the script was just written.
    template = template.replace('[php.directives]', '[php.directives]\n"opcache.file_update_protection" = 0')
    with tempfile.TemporaryDirectory() as tmp:
        config = Path(tmp) / 'example.toml'
        for setting, active in [('amphp = false', False), ('', False), ('amphp = true', True)]:
            config.write_text(template.replace('amphp = true', setting))
            run(config, active, 20 if active else 1)
        if stock:
            result = subprocess.run([stock, 'serve', '--config', config], capture_output=True, timeout=4)
            assert result.returncode == 2 and b'--features amphp' in result.stderr, result.stderr
        config.write_text(template.replace('amphp_concurrency = 20', ''))
        run(config, True, 1)
        for section, setting in [('[php]', 'ini = "max_execution_time=1"'),
                                 ('[php.directives]', 'max_execution_time = 1')]:
            config.write_text(template.replace(section, section + '\n' + setting))
            run(config, True, 20, idle=1.5)
        config.write_text(template.replace('children = 1', 'children = 4')
                          .replace('amphp_concurrency = 20', 'amphp_concurrency = 5'))
        run(config, True, 5, workers=4)
        check_early_exit(config)
        for setting, reason in [('amphp_concurrency = 33', b'1..=32'), ('children = 0', b'capacity')]:
            key = setting.split(' = ')[0]
            text = '\n'.join(setting if line.startswith(key + ' = ') else line for line in template.splitlines())
            config.write_text(text)
            result = subprocess.run([BIN / 'phrust', 'serve', '--config', config], capture_output=True, timeout=4)
            assert result.returncode == 2 and reason in result.stderr, result.stderr
        print('Invalid settings rejected before startup')


if __name__ == '__main__':
    main()
