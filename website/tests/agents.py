"""Test the public agent protocols through Caddy, or the internal PHP routes in CI."""
import hashlib
import json
import re
import sys
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ORIGIN = "https://phrust.dev"


def check_agents(base, *, through_proxy):
    def request(path, mime=None, status=200, method="GET", body=None, **headers):
        if not through_proxy:
            path = path.replace('/.well-known/', '/discovery/', 1)
        headers['User-Agent'] = 'Phrust-Site-Checks (+https://github.com/jakwinkler/phrust)'
        try:
            response = urlopen(Request(base + path, method=method, data=body, headers=headers), timeout=10)
        except HTTPError as error:
            response = error
        with response:
            assert response.status == status, (method, path, status, response.status)
            if mime:
                assert response.headers.get_content_type() == mime, (path, response.headers)
            return response.headers, response.read()

    def document(path, mime="application/json"):
        return json.loads(request(path, mime)[1])

    headers, html = request('/', 'text/html')
    links = ', '.join(headers.get_all('Link'))
    assert '</.well-known/api-catalog>; rel="api-catalog"' in links and 'rel="service-doc"' in links
    assert b'rel="ai-catalog"' in html
    headers, md = request('/', 'text/markdown', Accept='text/markdown')
    assert 'accept' in ','.join(headers.get_all('Vary')).lower()
    assert int(headers['x-markdown-tokens']) > 0 and b'# Phrust ' in md and b'phrust init .' in md
    for name in ('instructions', 'method', 'endpoint', 'documentation'):
        value = re.search(r'<meta name="agent:' + name + r'" content="([^"]+)">', html.decode())[1]
        assert f'  {name}: "{value}"'.encode() in md
    assert request('/', 'text/html', Accept='text/html, text/markdown;q=0.3')[1] == html
    assert request('/', 'text/markdown', method='HEAD', Accept='text/markdown')[1] == b''
    robots = request('/robots.txt', 'text/plain')[1]
    assert b'Content-Signal:' in robots and b'User-agent: OAI-SearchBot' in robots
    assert b'Agentmap: https://phrust.dev/.well-known/ai-catalog.json' in robots
    path = '/.well-known/search'
    headers, search = request(path + '?q=Laravel%20session', 'text/markdown')
    assert 'text/plain' in headers['accept-query'] and b'# Search results for: Laravel session' in search
    assert b'https://phrust.dev/docs/' in search
    for mime, message in [('text/plain', b'Laravel session'), ('application/json', b'{"q":"Laravel session"}')]:
        assert request(path, 'text/markdown', method='QUERY', body=message, **{'Content-Type': mime})[1] == search
    request(path, status=405, method='POST', body=b'')
    request(path + '?q=' + 'x'*257, status=400)
    request(path + '?q[]=example', status=400)
    assert b'No matching guides' in request(path + '?q=qwerty987654321', 'text/markdown')[1]
    assert b'Laravel session' not in request(path + '?q=LMDB', 'text/markdown')[1].split(b'## [')[0]

    catalog = document('/.well-known/api-catalog', 'application/linkset+json')['linkset'][0]
    assert catalog['anchor'] == ORIGIN + '/'
    for link in ['service-desc', 'service-doc', 'status']:
        target = catalog[link][0]
        assert target['href'].startswith(ORIGIN + '/')
        request(target['href'][len(ORIGIN):], target['type'])
    spec = document('/openapi.json', 'application/vnd.oai.openapi+json')
    assert spec['openapi'].startswith('3.') and path in spec['paths']
    for endpoint, ops in spec['paths'].items():
        mime = next(iter(ops['get']['responses']['200']['content']))
        request(endpoint, mime)
    assert document('/api/status')['status'] == 'ok'
    headers, body = request('/.well-known/ai-catalog.json', 'application/json')
    assert headers['Access-Control-Allow-Origin'] == '*'
    manifest = json.loads(body)
    assert manifest['specVersion'] and manifest['host']['displayName'] == 'Phrust'
    for entry in manifest['entries']:
        assert entry['identifier'].startswith('urn:air:phrust.dev:')
        assert 2 <= len(entry['representativeQueries']) <= 5 and 'data' not in entry
        assert entry['url'].startswith(ORIGIN + '/')
        request(entry['url'][len(ORIGIN):], entry['type'])
    skill = document('/.well-known/agent-skills/index.json')['skills'][0]
    content = request(skill['url'], 'text/markdown')[1]
    assert content.startswith(b'---\nname: phrust\n') and b'phrust init .' in content
    assert skill['digest'] == 'sha256:' + hashlib.sha256(content).hexdigest()
    assert document('/.well-known/poppy.json')['organization']['domain'] == 'phrust.dev'

    card = document('/.well-known/mcp/server-card.json')
    assert card['remotes'][0]['url'] == ORIGIN + '/mcp'
    assert card == document('/mcp/server-card', 'application/mcp-server-card+json')

    def rpc(method, params=None, *, status=200, **headers):
        message = {'jsonrpc': '2.0', 'method': method, 'params': params or {}}
        if status != 202:
            message['id'] = 7
        headers['Content-Type'] = 'application/json'
        headers['Accept'] = 'application/json, text/event-stream'
        body = request('/mcp', status=status, method='POST', body=json.dumps(message).encode(), **headers)[1]
        if status != 202:
            return json.loads(body)
        assert not body

    init = rpc('initialize', {'protocolVersion': '2025-11-25', 'capabilities': {},
                              'clientInfo': {'name':'phrust-test','version':'1.0'}})['result']
    assert init['serverInfo'] == card['serverInfo'] and 'tools' in init['capabilities']
    rpc('notifications/initialized', status=202)
    tools = rpc('tools/list', **{'MCP-Protocol-Version': init['protocolVersion']})['result']['tools']
    assert {tool['name'] for tool in tools} == {'search_phrust', 'read_phrust'}
    result = rpc('tools/call', {'name': 'search_phrust', 'arguments': {'query': 'Laravel session'}})
    matches = result['result']['content'][0]['text']
    assert matches in search.decode()
    first = re.search(r'^Canonical path `([^`]+)`$', matches, re.M)
    assert first
    page = rpc('tools/call', {'name': 'read_phrust', 'arguments': {'path': first[1]}})
    assert page['result']['content'][0]['text'].startswith('# ')
    assert ORIGIN + first[1] + '.md)' in matches.split('Canonical path', 1)[0]
    result = rpc('tools/call', {'name': 'read_phrust', 'arguments': {'path': '/docs/workers'}})
    assert result['result']['content'][0]['text'].startswith('# Worker mode')
    assert rpc('tools/call', {'name': 'read_phrust', 'arguments': {'path': '/missing'}})['error']['code'] == -32602
    assert rpc('ping')['result'] == {}
    request('/mcp', status=405)
    assert request('/', 'text/html')[1] == html
    print('Agent metadata, search, content negotiation, catalogs, skill digest and MCP calls passed')


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run with assertions enabled')
    check_agents(sys.argv[1].rstrip('/') if len(sys.argv) > 1 else ORIGIN, through_proxy=True)
