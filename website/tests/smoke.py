"""Verify the running site over HTTP. Uses only Python's standard library."""
from concurrent.futures import ThreadPoolExecutor
import csv
from html.parser import HTMLParser
import io
import json
from pathlib import Path
import re
from statistics import median
import sys
import tomllib
import zipfile
from urllib.error import HTTPError
from urllib.parse import urljoin, urlsplit
from urllib.request import Request, urlopen
from xml.etree import ElementTree

BASE = (sys.argv[1] if len(sys.argv) > 1 else 'http://127.0.0.1:8197').rstrip('/')
ORIGIN = 'https://phrust.dev'
USER_AGENT = 'Phrust-Site-Checks (+https://github.com/jakwinkler/phrust)'


def get(path, mime='text/html', status=200, accept="*/*"):
    try:
        headers = {'Accept': accept, 'User-Agent': USER_AGENT}
        response = urlopen(Request(BASE + path, headers=headers), timeout=6)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status)
        if mime:
            assert response.headers.get_content_type() == mime, (path, response.headers)
        data = response.read()
        assert data, path
        return data


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.links, self.ids, self.assets = [], set(), set()
        self.body = get(path).decode()
        self.feed(self.body)
        assert '<h1>' in self.body and '</html>' in self.body, path

    def handle_starttag(self, tag, attrs):
        info = dict(attrs)
        if 'id' in info:
            assert info['id'] not in self.ids
            self.ids.add(info['id'])
        if tag == 'a' and 'href' in info:
            self.links.append(info['href'])
        if tag in ('img', 'script') and 'src' in info:
            self.assets.add(info['src'])
        if tag == 'link' and info.get('rel') in ('stylesheet', 'preload', 'icon'):
            self.assets.add(info['href'])


def check_pages():
    sitemap = ElementTree.fromstring(get('/sitemap.xml', 'application/xml'))
    locations = [item.text for item in sitemap.findall('.//{*}loc')]
    assert all(url.startswith(ORIGIN + '/') for url in locations)
    urls = [urlsplit(url).path for url in locations]
    pages = {url: Page(url) for url in [*urls, '/search']}
    assert {'/', '/docs', '/benchmarks', '/testing', '/agents', '/about', '/compare'} <= pages.keys()
    assert {'/about', '/compare'} <= set(pages['/'].links)
    assert 'https://github.com/jakwinkler/phrust' in pages['/'].links
    assert {'#resources', '/docs/configuration'} <= set(pages['/'].links)
    assert '/compare' in pages['/benchmarks'].links
    docs = 'https://github.com/jakwinkler/phrust/blob/HEAD/docs/'
    markdown = get('/benchmarks.md', 'text/markdown').decode()
    for guide in ('benchmark-method.md', 'benchmark-history.md'):
        assert docs + guide in pages['/benchmarks'].links
        assert docs + guide in markdown
    assert any(link.startswith(docs + 'benchmark-history.md#') for link in pages['/about'].links)
    assert '/assets/jakub-winkler.jpg' in pages['/about'].assets
    assert 'https://github.com/jakwinkler' in pages['/about'].links
    for query, route in [('Jakub', '/about'), ('session%20isolation', '/compare')]:
        hits = json.loads(get('/search.json?q=' + query, 'application/json'))
        assert any(hit['url'] == route for hit in hits)
    index, full = get('/llms.txt', 'text/plain'), get('/llms-full.txt', 'text/plain')
    for endpoint in ['/llms.txt', '/benchmarks.json']:
        assert 'Read ' + ORIGIN + endpoint in pages['/agents'].body
    for metric in ('pss_mib', 'cpu_us', 'cycles_per_request'):
        assert metric in pages['/agents'].body
    for url in urls:
        assert f'rel="canonical" href="{ORIGIN}{url}"' in pages[url].body
        if url == '/':
            continue
        md = url + '.md'
        assert (ORIGIN + md + ')').encode() in index, md
        content = get(md, 'text/markdown')
        assert get(url, 'text/markdown', accept='text/markdown') == content, url
        assert get(url, accept='text/markdown;q=0, text/html').startswith(b'<!doctype html>'), url
        assert content.startswith(b'# ') and content in full, md
    assets = set()
    for path, page in pages.items():
        assets.update(page.assets)
        for link in page.links:
            target = urlsplit(urljoin(ORIGIN + path, link))
            if target.hostname != urlsplit(ORIGIN).hostname:
                continue
            if target.path not in pages:
                get(target.path, None)
            elif target.fragment:
                assert target.fragment in pages[target.path].ids, (path, link)
    for url in assets | {'/assets/fonts/geist-mono.woff2'}:
        assert url.startswith('/assets/')
        get(url, {'.svg': 'image/svg+xml', '.css': 'text/css', '.js': 'text/javascript',
                  '.woff2': 'font/woff2', '.jpg': 'image/jpeg', '.png': 'image/png'}['.' + urlsplit(url).path.split('.')[-1]])
    assert f'Sitemap: {ORIGIN}/sitemap.xml'.encode() in get('/robots.txt', 'text/plain')
    assert get('/not-a-page', status=404)
    assert 'docker run' in Page('/?setup=docker').body
    assert b'worker.php' in get('/docs/workers.md', 'text/markdown')
    config = get('/docs/configuration.md', 'text/markdown').decode()
    for table in ('[server]', '[php]', '[php.directives]', '[routing]', '[[routing.fallback]]',
                  '[pool]', '[[pool.route]]', '[pool.route.env]', '[store]'):
        assert '## ' + table + ' ' in config, table
    examples = [tomllib.loads(code) for code in re.findall(r'```toml\n(.*?)\n```', config, re.S)]
    assert examples[0]['pool']['mode'] == 'request-cycle'
    assert examples[0]['php']['directives']['memory_limit'] == '256M'
    assert any('store' in example for example in examples)
    version = re.search(r"version='([^']+)'", get('/install.sh', None).decode()).group(1)
    assert f'<span>{version}</span>' in pages['/'].body
    assert any(hit['url'] == '/docs/storage' for hit in json.loads(get('/search.json?q=LMDB', 'application/json')))
    print(f'{len(pages)} pages, Markdown, site navigation, search and assets passed')


def check_data():
    report = json.loads(get('/benchmarks.json', 'application/json'))
    rows = list(csv.DictReader(io.StringIO(get('/benchmarks.csv', 'text/csv').decode())))
    assert len(rows) == 20
    comparison = get('/compare.md', 'text/markdown').decode()
    assert '| Decision | Phrust | FrankenPHP |' in comparison
    assert '1 → 1 → 2' in comparison and 'session_start()' in comparison
    html = get('/compare').decode()
    download = '/assets/phrust-worker-comparison.zip'
    assert download in html and ORIGIN + download in comparison
    with zipfile.ZipFile(io.BytesIO(get(download, 'application/zip'))) as archive:
        assert archive.testzip() is None and 'test.sh' in archive.namelist()
        for server in ('phrust', 'frankenphp'):
            source = archive.read(server + '/index.php').decode().strip()
            assert source in comparison
            assert f'<mark>{server}_handle_request</mark>' in html
    gallery = re.findall(r'<img src="(/assets/gallery/[^"]+\.png)"', html)
    assert len(set(gallery)) == 4
    for path in gallery:
        assert ORIGIN + path in comparison and f'href="{path}"' in html
    home = get('/').decode()
    tables = dict(re.findall(r'<table data-usage="(\w+)">(.*?)</table>', home, re.S))
    units = {'pss_mib': 1, 'cycles_per_request': 0, 'cpu_us': 1}
    assert tables.keys() == units.keys()
    for app, route in report['routes'].items():
        for metric, digits in units.items():
            baseline = route['servers']['FrankenPHP']['median'][metric]
            phrust = route['servers']['Phrust']['median'][metric]
            for value in (baseline, phrust):
                assert f'<td>{value:,.{digits}f}</td>' in tables[metric]
            assert f'<td>{100 * (1 - phrust / baseline):.1f}%</td>' in tables[metric]
        for name, result in route['servers'].items():
            matches = [r for r in rows if r['framework'] == route['framework'] and r['server'] == name]
            assert len(matches) == len(result['runs']) == report['samples']
            value = f"{result['median']['rps']:,.0f} req/s"
            assert value in comparison and value in html, (app, name)
            for row, run in zip(matches, result['runs']):
                assert int(row['cycles']) == run['cycles'] > 0
                assert run['cycles'] / run['requests'] == run['cycles_per_request']
                assert run['pss_mib'] > 0 and run['cpu_us'] > 0
            for key, published in result['median'].items():
                values = [sample[key] for sample in result['runs']]
                assert [float(row[key]) for row in matches] == values
                assert abs(median(values) - published) <= .00051
            page = Page('/benchmarks?framework=' + app + '&metric=p95_ms').body
            assert f'data-framework="{app}"' in page
            assert 'data-unit="p95_ms" hidden' not in page
            assert 'data-chart="' + app + '" hidden' not in page
            assert f"{result['median']['p95_ms']:.3f}" in page
    print('All 20 rounds, exported values and computed medians passed')


def check_soak():
    path = '/benchmarks/soak'
    page = Page(path)
    md = get(path + '.md', 'text/markdown').decode()
    report = json.loads(get(path + '.json', 'application/json'))
    samples = get(path + '.csv', 'text/csv').decode()
    rows = list(csv.DictReader(io.StringIO(samples)))
    archive_path = '/assets/phrust-soak-2026-12-14.zip'
    prefix = 'phrust-soak-2026-12-14/'
    source = Path(__file__).resolve().parents[2] / 'bench/results/2026-12-14-zts-soak.json'
    if source.is_file():
        assert report == json.loads(source.read_text())
    for location in ('/', '/benchmarks', '/testing'):
        assert path in Page(location).links
    for link in (path + '.csv', path + '.json', archive_path):
        assert link in page.links and ORIGIN + link in md
    traces = dict(re.findall(r'<polyline class="(\w+)" points="([^"]+)"', page.body))
    with zipfile.ZipFile(io.BytesIO(get(archive_path, 'application/zip'))) as archive:
        assert archive.testzip() is None
        assert json.loads(archive.read(prefix + 'summary.json')) == report
        assert archive.read(prefix + 'samples.csv').decode().splitlines() == samples.splitlines()
        for mode, limit in [('cycle', 5000), ('steady', 0)]:
            log = [json.loads(line) for line in archive.read(prefix + 'raw/' + mode + '.jsonl').splitlines()]
            final = log.pop()
            run = report[mode]
            assert final == run['final'] and final['passed'] and final['seconds'] == 28800
            assert final['requests_per_child'] == limit and (limit or final['boots'] == 4)
            assert sum(final['clients']) == final['requests'] == run['requests']
            assert not any(run['errors'].values())
            assert run['high_anon_kib'] == max(r['anon_kib'] for r in log)
            warm = next(r for r in log if r['seconds'] >= 60)
            assert run['growth_kib'] == log[-1]['anon_kib'] - warm['anon_kib']
            for value in (final['requests'], final['evictions'], run['growth_kib']):
                assert f'{value:,}' in md and f'{value:,}' in page.body
            points = [tuple(map(float, pair.split(','))) for pair in traces[mode].split()]
            measured = [r for r in rows if int(r['worker_limit']) == limit]
            assert len(log) == len(measured) == len(points) == run['samples']
            for sample, row, point in zip(log, measured, points):
                assert all(float(row[key]) == value for key, value in sample.items())
                assert point == (sample['seconds'], 12288 - sample['anon_kib'])
    total = sum(run['requests'] for run in report.values())
    for location in ('/', '/benchmarks', path):
        assert f'{total:,}' in Page(location).body
    print(f'{total:,} soak requests and {len(rows):,} graph samples match raw logs and exports')


def check_reuse():
    def request(i):
        if i % 4 == 0:
            return get('/missing', status=404)
        if i % 4 == 1:
            return get('/docs.md', 'text/markdown')
        if i % 4 == 2:
            return get('/benchmarks.json', 'application/json')
        return get('/')
    expected = [request(i) for i in range(4)]
    with ThreadPoolExecutor(max_workers=8) as clients:
        for index, result in enumerate(clients.map(request, range(256))):
            assert result == expected[index % 4], index
    print('256 mixed responses across concurrent clients passed')


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run without -O so assertions are active')
    check_pages()
    check_data()
    check_soak()
    check_reuse()
