<?php
declare(strict_types=1);

// Stateless Streamable HTTP. This server reads only the website's in-memory
// guide collection. Tool arguments are never interpreted as filenames or URLs.
const MCP_VERSIONS = ['2025-11-25', '2025-06-18', '2025-03-26'];
const MCP_INFO = ['name'=>'dev.phrust/docs', 'title'=>'Phrust documentation', 'version'=>VERSION];
const MCP_CAPABILITIES = ['tools'=>['listChanged'=>false]];

function serverCard(): array
{
    $remote = ['type'=>'streamable-http','url'=>ORIGIN.'/mcp','supportedProtocolVersions'=>MCP_VERSIONS];
    return MCP_INFO + [
        '$schema'=>'https://static.modelcontextprotocol.io/schemas/v1/server-card.schema.json',
        'description'=>'Search and read public Phrust guides and benchmark reports.',
        'websiteUrl'=>ORIGIN.'/agents', 'remotes'=>[$remote],
        // Compatibility with readers of the earlier well-known card.
        'serverInfo'=>MCP_INFO, 'transport'=>$remote + ['endpoint'=>ORIGIN.'/mcp'], 'capabilities'=>MCP_CAPABILITIES,
    ];
}

function mcpTools(): array
{
    $pages = ['/', '/benchmarks', ...array_keys(guides())];
    $tools = [];
    foreach ([
        ['search_phrust', 'Search Phrust documentation and measurements by keyword.', 'query', ['minLength'=>1, 'maxLength'=>256]],
        ['read_phrust', 'Read a Phrust page using its canonical site path.', 'path', ['enum'=>$pages]],
    ] as [$name,$description,$field,$constraints]) {
        $tools[] = [
            'name'=>$name, 'description'=>$description,
            'inputSchema'=>['type'=>'object','required'=>[$field], 'additionalProperties'=>false,
                'properties'=>[$field=>['type'=>'string']+$constraints]],
            'annotations'=>['readOnlyHint'=>true,'openWorldHint'=>false],
        ];
    }
    return $tools;
}

function mcpError(mixed $id, int $code, string $message, int $status = 200): void
{
    http_response_code($status);
    asJson(['jsonrpc'=>'2.0','id'=>$id,'error'=>compact('code','message')]);
}

function handleMcp(): void
{
    header('Cache-Control: no-store');
    if (isset($_SERVER['HTTP_ORIGIN']) && $_SERVER['HTTP_ORIGIN'] !== ORIGIN) {
        mcpError(null,-32600,'Origin not allowed',403);
        return;
    }
    if ($_SERVER['REQUEST_METHOD'] !== 'POST') {
        header('Allow: POST');
        mcpError(null,-32600,'Use POST for this stateless MCP endpoint',405);
        return;
    }
    if (strtolower(trim(explode(';', $_SERVER['CONTENT_TYPE'] ?? '')[0])) !== 'application/json') {
        mcpError(null,-32600,'Expected application/json',415);
        return;
    }
    if (isset($_SERVER['HTTP_MCP_PROTOCOL_VERSION']) && !in_array($_SERVER['HTTP_MCP_PROTOCOL_VERSION'], MCP_VERSIONS, true)) {
        mcpError(null,-32600,'Unsupported protocol version',400);
        return;
    }
    $body = file_get_contents('php://input', length:32769);
    if ($body === false || strlen($body) > 32768) {
        mcpError(null,-32600,'Message too large',413);
        return;
    }
    try {
        $rpc = json_decode($body, false, 24, JSON_THROW_ON_ERROR);
    } catch (JsonException) {
        mcpError(null,-32700,'Parse error',400);
        return;
    }
    if (!is_object($rpc) || ($rpc->jsonrpc ?? null) !== '2.0' || !is_string($rpc->method ?? null)
        || (property_exists($rpc, 'id') && !is_string($rpc->id) && !is_int($rpc->id))) {
        mcpError(null,-32600,'Invalid request',400);
        return;
    }
    if (!isset($rpc->id)) {
        http_response_code(202);
        return;
    }
    $params = $rpc->params ?? new stdClass();
    if (!is_object($params)) {
        mcpError($rpc->id,-32602,'Expected an object for params');
        return;
    }
    switch ($rpc->method) {
        case 'initialize':
            $version = $params->protocolVersion ?? null;
            $result = ['protocolVersion'=>in_array($version, MCP_VERSIONS, true) ? $version : MCP_VERSIONS[0],
                'capabilities'=>MCP_CAPABILITIES, 'serverInfo'=>MCP_INFO];
            break;
        case 'ping':
            $result = new stdClass();
            break;
        case 'tools/list':
            $result = ['tools'=>mcpTools()];
            break;
        case 'tools/call':
            $args = $params->arguments ?? null;
            $name = $params->name ?? null;
            if (!is_object($args) || count((array)$args) !== 1) {
                mcpError($rpc->id,-32602,'Expected one tool argument');
                return;
            }
            if ($name === 'search_phrust' && validQuery($args->query ?? null) && trim($args->query) !== '') {
                $text = searchMarkdown(trim($args->query));
            } elseif ($name === 'read_phrust' && is_string($args->path ?? null)) {
                $text = match ($args->path) {
                    '/' => homepageMarkdown(),
                    '/benchmarks' => benchmarkMarkdown(report()),
                    default => isset(guides()[$args->path]) ? markdown(guides()[$args->path]) : null,
                };
            } else {
                $text = null;
            }
            if ($text === null) {
                mcpError($rpc->id,-32602,'Unknown tool or invalid arguments');
                return;
            }
            $result = ['content'=>[['type'=>'text','text'=>$text]]];
            break;
        default:
            mcpError($rpc->id,-32601,'Method not found');
            return;
    }
    asJson(['jsonrpc'=>'2.0','id'=>$rpc->id,'result'=>$result]);
}
