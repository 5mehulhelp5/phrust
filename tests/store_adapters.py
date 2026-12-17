"""Requires the Composer fixtures installed by tests/setup-apps.sh."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import tempfile

from in_process import fetch, server
from store import INI, MEMORY

ROOT = Path(__file__).resolve().parents[1]
BOOT = r"""<?php
$loader = require ROOT . '/apps/APP/vendor/autoload.php';
$loader->addPsr4('Phrust\\', ROOT . '/php/src');
$loader->addPsr4('Psr\\SimpleCache\\', ROOT . '/apps/laravel/vendor/psr/simple-cache/src');
function check(bool $valid): void {
    if (!$valid) throw new Exception('adapter assertion failed');
}
while (phrust_handle_request(static function () {
    $miss = new stdClass();
    check(Phrust\Cache::get('unassigned', $miss) === $miss);
    check(Phrust\Cache::set('nil', null));
    check(!Phrust\Cache::add('nil', 'replacement'));
    check(Phrust\Cache::remember('nil', 30, fn() => 5) === null);
    check(Phrust\Cache::remember('expensive', 30, fn() => 7) === 7);
    check(Phrust\Cache::set('counter', 10));
    check(Phrust\Cache::increment('counter', -1) === 9);
    $cache = new Phrust\SimpleCache();
    check($cache->setMultiple(['x' => ["a\0", true], 'y' => '1'], new DateInterval('PT2M')));
    check($cache->getMultiple(['x', 'y', 'z'], false) === ['x' => ["a\0", true], 'y' => '1', 'z' => false]);
    check($cache->set('x', 2, 0) && !$cache->has('x'));
    check($cache->deleteMultiple(['x', 'y']));
    try {
        $cache->get('bad:key');
        throw new Exception('key accepted');
    } catch (Psr\SimpleCache\InvalidArgumentException $expected) {}
    BODY
    echo json_encode([$session->getId(), $count]);
})) {}
"""

SYMFONY = r"""
    $pool = new Symfony\Component\Cache\Adapter\Psr16Adapter($cache);
    $item = $pool->getItem('item');
    check($pool->save($item->set('symfony')));
    check($pool->getItem('item')->get() === 'symfony');
    $storage = new Symfony\Component\HttpFoundation\Session\Storage\NativeSessionStorage();
    $session = new Symfony\Component\HttpFoundation\Session\Session($storage);
    $session->start();
    check(in_array(session_module_name(), ['phrust', 'user'], true));
    $count = $session->get('count', 0) + 1;
    $session->set('count', $count);
    $session->save();
"""

LARAVEL = r"""
    $repo = new Illuminate\Cache\Repository(new Phrust\LaravelStore());
    check($repo->put('laravel:key', 12, 300));
    check(!$repo->add('laravel:key', 999, 300));
    check($repo->increment('laravel:key') === 13);
    check($repo->decrement('laravel:key', 3) === 10);
    check($repo->many(['laravel:key']) === ['laravel:key' => 10]);
    check($repo->touch('laravel:key', 60));
    $session = new Illuminate\Session\Store('PHPSESSID', new Phrust\LaravelSessionHandler(60), $_COOKIE['PHPSESSID'] ?? null);
    $session->start();
    $count = $session->get('count', 0) + 1;
    $session->put('count', $count);
    $session->save();
"""


def exercise(app, body):
    source = BOOT.replace('ROOT', json.dumps(str(ROOT))).replace('APP', app).replace('BODY', body)
    with server(1, source=source, extra=MEMORY, ini=INI if app == "symfony" else "") as (_, port, _, _):
        def read(sid=""):
            headers = {"Cookie": "PHPSESSID=" + sid} if sid else {}
            code, raw, _ = fetch(port, "/", headers=headers)
            assert code == 200, (code, raw)
            return json.loads(raw)
        first, count = read()
        assert count == 1 and first
        second, count = read()
        assert count == 1 and first != second
        assert read(first) == [first, 2]
        print(app, "adapter passed", flush=True)


def concurrent_add(backend):
    # Both requests serialize before either can write. A get-then-put
    # implementation would let both callers report success.
    php = r"""<?php
    $loader = require ROOT . '/apps/laravel/vendor/autoload.php';
    $loader->addPsr4('Phrust\\', ROOT . '/php/src');
    final class Sample {
        public function __construct(public string $id) {}
        public function __serialize(): array {
            touch(__DIR__ . '/arrived-' . $this->id);
            $deadline = microtime(true) + 3;
            while (count(glob(__DIR__ . '/arrived-*')) < 2) {
                if (microtime(true) >= $deadline) throw new Exception('Second writer never arrived');
                usleep(1000);
            }
            return ['id' => $this->id];
        }
    }
    while (phrust_handle_request(static function () {
        $repo = new Illuminate\Cache\Repository(new Phrust\LaravelStore());
        echo json_encode(isset($_GET['id'])
            ? $repo->add('sample', new Sample($_GET['id']), 60)
            : $repo->get('sample')->id);
    })) {}
    """.replace('ROOT', json.dumps(str(ROOT)))
    with tempfile.TemporaryDirectory() as directory:
        config = MEMORY if backend == 'memory' else f'[store]\nbackend="lmdb"\npath="{directory}/data"\n'
        with server(2, source=php, extra=config, in_process=backend == 'memory') as (_, port, _, _):
            def request(path):
                code, raw, _ = fetch(port, path)
                assert code == 200, (code, raw)
                return json.loads(raw)
            with ThreadPoolExecutor(2) as pool:
                results = list(pool.map(request, ['/?id=one', '/?id=two']))
            assert sorted(results) == [False, True], results
            assert request('/') == ('one' if results[0] else 'two')
            print(backend, 'concurrent Laravel add passed', flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are active")
    exercise("symfony", SYMFONY)
    exercise("laravel", LARAVEL)
    concurrent_add("memory")
    concurrent_add("lmdb")
