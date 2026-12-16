"""Run after tests/setup-apps.sh in a disposable checkout, with a ZTS binary."""
import http.client
from http.cookies import SimpleCookie
import os
from pathlib import Path
import sys

from in_process import HOST, server

ROOT = Path(__file__).resolve().parents[1]


def exercise(app, local, mode):
    public = ROOT / 'apps' / app / 'public'
    fixture = ROOT / 'docs/fixtures' / app / 'public/phrust-worker.php'
    assert (public / 'phrust-worker.php').read_bytes() == fixture.read_bytes()
    os.environ.update(APP_ENV='prod' if app == 'symfony' else 'production', APP_DEBUG='0')
    with server(1, public=public, extra=f'request_format="{mode}"', in_process=local) as (_, port, _, _):
        sessions = {name: SimpleCookie() for name in ['alice', 'bob', 'guest']}
        boots = set()

        def request(name, path, data=None, expected=200):
            cookies = sessions[name]
            headers = {'Cookie': '; '.join(f'{key}={value.coded_value}' for key, value in cookies.items())}
            if data is not None:
                headers['Content-Type'] = 'application/x-www-form-urlencoded'
            connection = http.client.HTTPConnection(HOST, port, timeout=8)
            try:
                connection.request('GET' if data is None else 'POST', path, data, headers)
                result = connection.getresponse()
                body = result.read()
                assert result.status == expected, (app, path, result.status, body[:100])
                boots.add(result.getheader('X-Phrust-Boot'))
                for header in result.headers.get_all('Set-Cookie', []):
                    cookies.load(header)
                return body
            finally:
                connection.close()

        for who in ('alice', 'bob'):
            if app == 'symfony':
                request(who, '/login', f'_username={who}&_password={who}-secret', 302)
            else:
                assert f'logged-in={who}'.encode() in request(who, f'/login/{who}')
        for _ in range(10):
            for who in ('alice', 'guest', 'bob'):
                body = request(who, '/whoami')
                assert b'user=' + (b'anonymous' if who == 'guest' else who.encode()) + b' ' in body
        if app == 'symfony':
            request('alice', '/admin')
            request('bob', '/admin', expected=403)
        else:
            request('alice', '/logout')
            assert b'user=anonymous ' in request('alice', '/whoami')
            assert b'user=bob ' in request('bob', '/whoami')
        assert len(boots) == 1 and None not in boots, boots


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run with assertions enabled')
    for local in ([False] if '--process-only' in sys.argv else [True, False]):
        for app in ('symfony', 'laravel'):
            for mode in ('cgi', 'native'):
                exercise(app, local, mode)
                print(app, 'ZTS' if local else 'process', mode, 'worker passed', flush=True)
