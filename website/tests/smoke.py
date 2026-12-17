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

from agents import check_agents

BASE = (sys.argv[1] if len(sys.argv) > 1 else 'http://127.0.0.1:8197').rstrip('/')
ORIGIN = 'https://phrust.dev'
GTM = 'https://www.googletagmanager.com/gtm.js?id=GTM-PMV7S4MV'
USER_AGENT = 'Phrust-Site-Checks (+https://github.com/jakwinkler/phrust)'


def get(path, mime='text/html', status=200, accept="*/*"):
    # Caddy rewrites only the published discovery URLs in production.
    if BASE.startswith('http://127.0.0.1:') and path.startswith('/.well-known/'):
        path = path.replace('/.well-known/', '/discovery/', 1)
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
        if tag == 'script' and info.get('src') == GTM:
            assert 'async' in info
        elif tag in ('img', 'script') and 'src' in info:
            self.assets.add(info['src'])
        if tag == 'link' and info.get('rel') in ('stylesheet', 'preload', 'icon'):
            self.assets.add(info['href'])


def check_pages():
    sitemap = ElementTree.fromstring(get('/sitemap.xml', 'application/xml'))
    locations = [item.text for item in sitemap.findall('.//{*}loc')]
    assert all(url.startswith(ORIGIN + '/') for url in locations)
    urls = [urlsplit(url).path for url in locations]
    assert len(set(urls)) == len(urls) and '/search' not in urls
    pages = {url: Page(url) for url in [*urls, '/search']}
    # Render the production host in CI without sending test traffic to Google.
    for path in ('/', '/docs', '/benchmarks'):
        request = Request(BASE + path, headers={'Host': 'phrust.dev', 'User-Agent': USER_AGENT})
        with urlopen(request, timeout=6) as response:
            head = response.read().decode().split('</head>', 1)[0]
        assert head.count(GTM) == 1 and head.count("gtag('js', new Date());") == 1, path
        if urlsplit(BASE).hostname == '127.0.0.1':
            assert GTM not in pages[path].body, path
    assert {'/', '/docs', '/benchmarks', '/testing', '/agents', '/about', '/compare'} <= pages.keys()
    assert {'/about', '/compare'} <= set(pages['/'].links)
    assert 'https://github.com/jakwinkler/phrust' in pages['/'].links
    assert {'#resources', '/docs/configuration'} <= set(pages['/'].links)
    assert '/compare' in pages['/benchmarks'].links
    for location in ('/', '/benchmarks', '/testing', '/docs/amphp'):
        assert '/benchmarks/modes' in pages[location].links
    docs = 'https://github.com/jakwinkler/phrust/blob/HEAD/docs/'
    markdown = get('/benchmarks.md', 'text/markdown').decode()
    for guide in ('benchmark-method.md', 'benchmark-history.md', '1.0.1.md#release-checks'):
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
        md = '/index.md' if url == '/' else url + '.md'
        assert (ORIGIN + md + ')').encode() in index, md
        content = get(md, 'text/markdown')
        assert get(url, 'text/markdown', accept='text/markdown') == content, url
        assert get(url, accept='text/markdown;q=0, text/html').startswith(b'<!doctype html>'), url
        assert content.startswith(b'---\nagent:\n') and b'/.well-known/search?q={query}' in content, md
        body = content.split(b'\n---\n\n', 1)[1]
        assert body.startswith(b'# ') and (url == '/' or body in full), md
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
    assert f'Installer {version}' in pages['/'].body
    assert f'installer ships {version}' in pages['/docs'].body
    assert f'<span>{version}</span>' in pages['/'].body
    assert '/docs/amphp' in pages['/'].links and '/docs/amphp' in pages['/docs/workers'].links
    assert 'Experimental' in pages['/docs/amphp'].body and 'amp-overlap' in pages['/docs/amphp'].ids
    amp = get('/docs/amphp.md', 'text/markdown').decode()
    assert '\n# AMPHP (Experimental)' in amp and '--features amphp' in amp
    assert 'finally' in amp and 'session startup' in amp and 'amphp_concurrency' in config
    toml = tomllib.loads(re.search(r'```toml\n(.*?)\n```', amp, re.S).group(1))
    assert toml['pool']['amphp'] is True and toml['pool']['amphp_concurrency'] == 2
    assert any(hit['url'] == '/docs/amphp' for hit in json.loads(get('/search.json?q=AMPHP', 'application/json')))
    samples = list(csv.DictReader(io.StringIO(get('/assets/rc2-amphp.csv', None).decode())))
    assert len(samples) == 60 and all(r['http_200'] == r['n'] for r in samples)
    for framework in ('symfony', 'laravel'):
        for slots in ('0', '5', '20'):
            group = [float(r['rps']) for r in samples if r['framework'] == framework
                     and r['route'] == 'lookup' and r['workers'] == '4' and r['slots'] == slots]
            assert len(group) == 3 and f'{median(group):,.0f}' in amp
    assert any(hit['url'] == '/docs/storage' for hit in json.loads(get('/search.json?q=LMDB', 'application/json')))
    print(f'{len(pages)} pages, Markdown, site navigation, search and assets passed')


def check_modes():
    path = '/benchmarks/modes'
    page = Page(path)
    md = get(path + '.md', 'text/markdown').decode()
    report = json.loads(get(path + '.json', 'application/json'))
    rows = list(csv.DictReader(io.StringIO(get(path + '.csv', 'text/csv').decode())))
    assert len(rows) == 99 and report['requests'] == sum(int(r['n']) for r in rows)
    assert 'full_page: 0' in md and 'AMPHP is unavailable' in md
    assert set(report['apps']) == {'magento', 'symfony', 'laravel'}
    assert 'Magento · Homepage' in Page(path + '?app[]=other&route[]=missing').body
    samples = {}
    for r in rows:
        key = 'amp' + r['slots'] if r['mode'] == 'amphp' else r['mode']
        sample = (r['app'], r['route'], key, int(r['run']))
        assert sample not in samples and r['workers'] == '4'
        assert int(r['n']) == int(r['http_200']) > 0 and float(r['p95_ms']) > 0
        assert abs(float(r['rps']) - int(r['n']) / float(r['seconds'])) < .02
        samples[sample] = r
    for app, info in report['apps'].items():
        shop = app == 'magento'
        assert info['full_page_cache'] is False
        assert info['amphp_supported_in_fixture'] == (not shop)
        assert info['connections'] == (8 if shop else 96)
        assert set(info['routes']) == ({'home', 'category', 'product'} if shop else {'json', 'lookup'})
        for route, data in info['routes'].items():
            modes = {'request-cycle', 'process', 'zts'}
            assert set(data['results']) == (modes if shop else modes | {'amp1', 'amp5', 'amp20'})
            chart = Page(f'{path}?app={app}&route={route}').body.split('class="mode-plot"')[1].split('</section>')[0]
            assert chart.count('data-mode=') == len(data['results'])
            for key, result in data['results'].items():
                assert [v['run'] for v in result['runs']] == [1, 2, 3]
                for run in result['runs']:
                    row = samples.pop((app, route, key, run['run']))
                    assert int(row['slots']) == result['slots_per_worker']
                    assert int(row['connections']) == info['connections']
                    assert run['requests'] == int(row['n'])
                    for metric in ('seconds', 'rps', 'p95_ms', 'http_200'):
                        assert run[metric] == float(row[metric])
                rate = median(x['rps'] for x in result['runs'])
                assert result['median_rps'] == rate
                assert all(f'{rate:,.2f}' in text for text in (page.body, chart, md))
    assert not samples
    print('All 99 mode samples, medians, route selections and cache labels passed')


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


def check_emcube():
    path = '/benchmarks/emcube'
    page = Page(path)
    md = get(path + '.md', 'text/markdown').decode()
    report = json.loads(get(path + '.json', 'application/json'))
    samples = list(csv.DictReader(io.StringIO(get(path + '.csv', 'text/csv').decode())))
    for location in ('/', '/benchmarks', '/testing', '/benchmarks/soak'):
        assert path in Page(location).links
    for ext in ('.csv', '.json'):
        assert path + ext in page.links and ORIGIN + path + ext in md
    soak, browser = report['soak'], report['chromium']
    assert soak['status'] == 'passed' and not soak['idle_timer_patch']
    assert browser['passed'] and browser['clean_exit'] and browser['idle_timer_patch']
    assert len(samples) == 4 * soak['sample_count'] == 5760
    assert sum(soak['statuses'].values()) == sum(soak['pools'].values()) == soak['requests']
    assert soak['pages']['missing'] == soak['statuses']['404']
    assert soak['pages']['add'] == soak['statuses']['302']
    views = sum(r['filled'] + r['empty'] for r in browser['checks'].values())
    assert views == sum(r['badges'] for r in browser['checks'].values()) == 738
    for text in [f"{soak['requests']:,}", f"{views} cart views", 'A full day with the timer fix remains unverified']:
        assert text in page.body and text in md
    for scope, total in soak['pools'].items():
        rows = [r for r in samples if r['scope'] == scope]
        assert len(rows) == 1440 and int(rows[-1]['scope_requests']) == total
        assert int(rows[-1]['requests']) == soak['requests'] and int(rows[-1]['guest_adds']) == soak['pages']['add']
        if scope in ('zts', 'pool'):
            assert all(row['ready'] == 'True' for row in rows) and not soak['samples_not_ready']
            assert int(rows[-1]['recycles']) == soak['counters'][scope + '_recycle']
            assert max(int(row['anon_kib']) for row in rows) == soak[scope]['peak_anon_kib']
            p95 = [int(row['interval_p95_ms']) for row in rows]
            assert all(p95[i] > p95[i+1] for i in range(0, 1440, 10))
            assert f'{median(p95[::10]):.0f} ms' in md
    for metric, hours in [('anon', 24), ('p95', 1), ('recycles', 6)]:
        body = Page(f'{path}?measure={metric}&hours={hours}').body
        top = float(re.search(r'data-top="([^"]+)"', body)[1])
        lines = dict(re.findall(r'<polyline class="(\w+)" points="([^"]+)"', body))
        assert set(lines) == {'zts', 'pool'}
        for mode, line in lines.items():
            rows = [r for r in samples if r['scope'] == mode][-hours*60:]
            for i, (row, point) in enumerate(zip(rows, line.split(), strict=True)):
                minute, y = map(float, point.split(','))
                assert minute == 1440 - hours*60 + i + 1
                expected = {'anon': int(row['anon_kib'])/1024, 'p95': int(row['interval_p95_ms']),
                            'recycles': int(row['recycles'])}[metric]
                assert abs(top - y - expected) < .00501
    print('24-hour emCube timeline, load bursts and separate Chromium results match the exports')


def check_activity():
    data = json.loads(get('/activity.json', 'application/json'))
    assert '/activity' in Page('/').links and '/activity' in Page('/compare').links
    assert '/activity.json' in Page('/activity').links
    assert get('/activity') == get('/activity?view[]=x&range=invalid&measure=foo')
    projects = data['projects']
    assert [p['repo'] for p in projects.values()] == ['jakwinkler/phrust', 'php/frankenphp']
    first = data['from'][:10]
    last = data['as_of'][:10]
    shared = max(first, *(project['first_commit'] for project in projects.values()))
    for window, start in [('2y', first), ('shared', shared)]:
        for metric in ['commits', 'days', 'merged', 'releases']:
            page = Page('/activity?range=' + window + '&measure=' + metric)
            rows = re.findall(r'<tr><th scope="row">([0-9-]+)</th>(.*?)</tr>', page.body, re.S)
            if window == '2y':
                assert len(rows) == 25
            assert rows[0][0] == last[:7] and rows[-1][0] == start[:7]
            for i, project in enumerate(projects.values()):
                series = project['daily']['commits' if metric == 'days' else metric]
                assert all(first <= date <= last and n > 0 for date, n in series.items())
                for month, cells in rows:
                    value = re.findall(r'<td>(.*?)</td>', cells)[i]
                    counts = [n for day, n in series.items() if day.startswith(month) and day >= start]
                    if month < project['first_commit'][:7]:
                        assert value == '—' and not counts
                    else:
                        assert int(value) == (len(counts) if metric == 'days' else sum(counts))
    print('GitHub monthly values, shared history and pre-project gaps match daily JSON')


def check_reuse():
    def request(i):
        if i % 4 == 0:
            return get('/missing', status=404)
        if i % 4 == 1:
            return get('/', 'text/markdown', accept='text/markdown')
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
    check_agents(BASE, through_proxy=not BASE.startswith('http://127.0.0.1:'))
    check_data()
    check_modes()
    check_soak()
    check_emcube()
    check_activity()
    check_reuse()
