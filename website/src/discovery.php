<?php
declare(strict_types=1);

const SEARCH_AGENT = [
    'endpoint' => ORIGIN.'/.well-known/search?q={query}',
    'method' => 'GET',
    'instructions' => 'Search Phrust guides, configuration, framework tests and benchmarks with short keywords.',
    'documentation' => ORIGIN.'/agents#agent-search',
];
const DISCOVERY_LINKS = '</llms.txt>; rel="help"; type="text/plain", '
    .'</.well-known/api-catalog>; rel="api-catalog"; type="application/linkset+json", '
    .'</agents>; rel="service-doc"; type="text/html", '
    .'</openapi.json>; rel="service-desc"; type="application/vnd.oai.openapi+json", '
    .'</.well-known/ai-catalog.json>; rel="ai-catalog"; type="application/json"';

function sitemap(): string
{
    $xml = '<?xml version="1.0" encoding="UTF-8"?>'."\n"
        .'<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">'."\n";
    foreach (['/', '/benchmarks', ...array_keys(guides())] as $path) {
        $xml .= '  <url><loc>'.h(ORIGIN.$path)."</loc></url>\n";
    }
    return $xml."</urlset>\n";
}

function robots(): string
{
    $allow = "Allow: /\nContent-Signal: search=yes, ai-input=yes, ai-train=no\n\n";
    $text = "User-agent: *\n".$allow;
    foreach (['OAI-SearchBot', 'ChatGPT-User', 'Claude-SearchBot', 'Claude-User', 'PerplexityBot', 'Perplexity-User', 'Googlebot', 'bingbot'] as $bot) {
        $text .= "User-agent: $bot\n";
    }
    return $text.$allow
        ."User-agent: GPTBot\nUser-agent: ClaudeBot\nUser-agent: CCBot\nDisallow: /\n\n"
        .'Sitemap: '.ORIGIN."/sitemap.xml\nAgentmap: ".ORIGIN."/.well-known/ai-catalog.json\n";
}

function homepageMarkdown(): string
{
    return '# Phrust '.VERSION."\n\nA Rust HTTP/1.1 server with embedded PHP. Start with a fresh PHP request cycle. "
        ."Persistent workers need application state cleanup between requests. A warm parent can also fork a child per request.\n\n"
        ."## Install on Linux x86-64\n\nIncludes PHP 8.5.13 ZTS. Requires glibc 2.35 or later and libgcc. Run the final two commands in your project.\n\n"
        ."```sh\n".INSTALL."\n".CLI_START."\n```\n\n"
        ."[Quick start](".ORIGIN."/docs.md) · [Test an application](".ORIGIN."/testing.md) · [Source](".REPO.")\n\n"
        .benchmarkMarkdown(report())."\n\n## Find a guide\n\n".agentIndex(guides(), false);
}

// Keep the metadata identical to the HTML head. JSON strings are valid YAML scalars.
function asMarkdown(string $body): void
{
    $text = "---\nagent:\n";
    foreach (SEARCH_AGENT as $key=>$value) {
        $text .= "  $key: ".json_encode($value, JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES)."\n";
    }
    $text .= "---\n\n".$body;
    header('X-Markdown-Tokens: '.(int)ceil(strlen($text) / 4));
    asText($text, 'text/markdown');
}

function asJson(array $value, string $mime = 'application/json'): void
{
    asText(json_encode($value, JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR)."\n", $mime);
}

function validQuery(mixed $value): bool
{
    return is_string($value) && strlen($value) <= 256 && preg_match('//u', $value) === 1;
}

function handleAgentSearch(): void
{
    header('X-Robots-Tag: noindex');
    header('Accept-Query: text/plain, application/json');
    $query = $_GET['q'] ?? '';
    $method = $_SERVER['REQUEST_METHOD'] ?? 'GET';
    if ($method === 'QUERY') {
        $type = strtolower(trim(explode(';', $_SERVER['CONTENT_TYPE'] ?? '')[0]));
        $body = file_get_contents('php://input', length:4097);
        if ($body === false || strlen($body) > 4096) {
            http_response_code(413);
            asText("Search message too large.\n");
            return;
        }
        if ($type === 'text/plain') {
            $query = $body;
        } elseif ($type === 'application/json') {
            $input = json_decode($body, true, 4);
            $query = $input['q'] ?? $input['query'] ?? null;
        } else {
            http_response_code(415);
            asText("Expected text/plain or application/json.\n");
            return;
        }
    } elseif (!in_array($method, ['GET','HEAD'], true)) {
        header('Allow: GET, HEAD, QUERY');
        http_response_code(405);
        asText("Method not allowed.\n");
        return;
    }
    if (!validQuery($query)) {
        http_response_code(400);
        asText("Expected a single UTF-8 search query of up to 256 bytes.\n");
        return;
    }
    asMarkdown(searchMarkdown(trim($query)));
}

function searchMarkdown(string $query): string
{
    // Do not interpolate query markup or line breaks into agent instructions.
    $label = preg_replace('/[^\p{L}\p{N} ._-]/u', ' ', $query) ?? '';
    $text = '# Search results for: '.($query === '' ? 'Phrust' : $label)."\n\n";
    foreach (results(guides(), $query) as $entry) {
        $text .= '## ['.$entry['title'].']('.ORIGIN.$entry['url'].'.md)'."\n\n".$entry['summary']."\n\n"
            .'Canonical path `'.$entry['url'].'`'."\n\n";
    }
    return str_contains($text, '## [') ? $text : $text."No matching guides. Try fewer keywords or consult [the index](".ORIGIN."/llms.txt).\n";
}

const SKILL_PATH = '/.well-known/agent-skills/phrust/SKILL.md';
const SKILL_DESCRIPTION = 'Install and configure Phrust for a PHP project, then test request handling and worker isolation.';

function phrustSkill(): string
{
    return "---\nname: phrust\ndescription: ".SKILL_DESCRIPTION."\n---\n\n".file_get_contents(ROOT.'/data/phrust-skill.md');
}

function skillIndex(): array
{
    return [
        '$schema'=>'https://schemas.agentskills.io/discovery/0.2.0/schema.json',
        'skills'=>[[
            'name'=>'phrust', 'description'=>SKILL_DESCRIPTION, 'type'=>'skill-md',
            'url'=>SKILL_PATH, 'digest'=>'sha256:'.hash('sha256', phrustSkill()),
        ]],
    ];
}

function apiCatalog(): array
{
    return ['linkset'=>[[
        'anchor'=>ORIGIN.'/',
        'service-desc'=>[['href'=>ORIGIN.'/openapi.json', 'type'=>'application/vnd.oai.openapi+json']],
        'service-doc'=>[['href'=>ORIGIN.'/agents', 'type'=>'text/html']],
        'status'=>[['href'=>ORIGIN.'/api/status', 'type'=>'application/json']],
    ]]];
}

function aiCatalog(): array
{
    $entries = [];
    foreach ([
        ['docs:openapi', 'Phrust documentation and measurements', 'application/vnd.oai.openapi+json', '/openapi.json',
            ['How do I find PHP configuration guides?', 'Where are the Symfony and Laravel benchmark samples?']],
        ['server:mcp', 'Phrust documentation server', 'application/mcp-server-card+json', '/mcp/server-card',
            ['Find the Laravel worker guide.', 'Read the PHP session reset instructions.']],
        ['setup:skill', 'Configure Phrust', 'text/markdown', SKILL_PATH,
            ['How do I start a PHP project with Phrust?', 'How do I test a worker before deployment?']],
    ] as [$id, $name, $type, $path, $queries]) {
        $entries[] = ['identifier'=>'urn:air:phrust.dev:'.$id, 'displayName'=>$name, 'type'=>$type,
            'url'=>ORIGIN.$path, 'representativeQueries'=>$queries];
    }
    return ['specVersion'=>'0.9', 'host'=>['displayName'=>'Phrust', 'identifier'=>ORIGIN.'/', 'documentationUrl'=>ORIGIN.'/agents'], 'entries'=>$entries];
}

function openApi(): array
{
    $paths = [];
    foreach ([
        '/.well-known/search'=>['searchGuides', 'Search the Phrust documentation in Markdown', 'text/markdown'],
        '/search.json'=>['searchJson', 'Search for guides by keyword', 'application/json'],
        '/benchmarks.json'=>['workerBenchmarks', 'Read RC1 Symfony and Laravel worker measurements', 'application/json'],
        '/benchmarks/modes.json'=>['executionModes', 'Compare RC2 execution modes by route', 'application/json'],
        '/benchmarks/soak.json'=>['cacheSoak', 'Read the eight-hour cache soak report', 'application/json'],
        '/benchmarks/emcube.json'=>['storefrontSoak', 'Read the emCube soak and browser checks', 'application/json'],
        '/activity.json'=>['repositoryActivity', 'Read the GitHub activity snapshot', 'application/json'],
        '/api/status'=>['docsStatus', 'Check the documentation API and report sources', 'application/json'],
    ] as $path=>[$id,$description,$mime]) {
        $schema = match ($id) {
            'searchGuides'=>['type'=>'string'],
            'searchJson'=>['type'=>'array', 'items'=>['type'=>'object','required'=>['url','title','summary'],
                'properties'=>array_fill_keys(['url','title','summary'], ['type'=>'string'])]],
            default=>['type'=>'object'],
        };
        $op = ['operationId'=>$id, 'summary'=>$description, 'responses'=>[
            '200'=>['description'=>$description, 'content'=>[$mime=>['schema'=>$schema]]],
        ]];
        if (str_starts_with($id, 'search')) {
            $op['parameters'] = [['name'=>'q', 'in'=>'query', 'schema'=>['type'=>'string','maxLength'=>256]]];
            $op['responses']['400'] = ['description'=>'Expected a single UTF-8 query of at most 256 bytes'];
        }
        if ($path === '/api/status') {
            $op['responses']['503'] = ['description'=>'Documentation unavailable'];
        }
        $paths[$path] = ['get'=>$op];
    }
    return ['openapi'=>'3.1.0','info'=>['title'=>'Phrust documentation API','version'=>VERSION],
        'servers'=>[['url'=>ORIGIN]], 'paths'=>$paths];
}

function discovery(string $path): bool
{
    // Caddy maps the reserved public paths to ordinary PHP routes.
    if (str_starts_with($path, '/discovery/')) {
        $path = '/.well-known/'.substr($path, strlen('/discovery/'));
    }
    switch ($path) {
        case '/.well-known/api-catalog':
            asJson(apiCatalog(), 'application/linkset+json');
            return true;
        case '/.well-known/ai-catalog.json':
            header('Access-Control-Allow-Origin: *');
            asJson(aiCatalog());
            return true;
        case '/.well-known/agent-skills/index.json':
            asJson(skillIndex());
            return true;
        case SKILL_PATH:
            asText(phrustSkill(), 'text/markdown');
            return true;
        case '/.well-known/mcp/server-card.json':
        case '/mcp/server-card':
            header('Access-Control-Allow-Origin: *');
            asJson(serverCard(), $path === '/mcp/server-card' ? 'application/mcp-server-card+json' : 'application/json');
            return true;
        case '/.well-known/poppy.json':
            asJson(['protocol_version'=>'1.0','organization'=>['name'=>'Phrust','domain'=>'phrust.dev'],
                'web'=>(object)[], 'apis'=>[['type'=>'openapi', 'url'=>ORIGIN.'/openapi.json',
                    'description'=>'Search public guides and read PHP benchmark data.']]]);
            return true;
        case '/openapi.json':
            asJson(openApi(), 'application/vnd.oai.openapi+json');
            return true;
        case '/api/status':
            $ok = isset(guides()['/docs'], report()['routes']['symfony']) && is_readable(ROOT.'/data/phrust-skill.md');
            http_response_code($ok ? 200 : 503);
            asJson(['status'=>$ok ? 'ok' : 'unavailable','version'=>VERSION]);
            return true;
        default:
            return false;
    }
}
