<?php
declare(strict_types=1);

// Identical handler and socket operations in the regular and Fiber workers.
// Each request owns its data. It never keeps an RC2 native object alive.
final readonly class Input
{
    public function __construct(
        public string $method,
        public string $path,
        public string $query,
        public array $headers,
        public string $body,
        public string $peer,
    ) {}

    public function header(string $name): string
    {
        foreach ($this->headers as [$key, $value]) {
            if (strcasecmp($key, $name) === 0) {
                return $value;
            }
        }
        return '';
    }
}

final readonly class WaitFor
{
    public function __construct(
        public int $until,
        public mixed $stream = null,
        public bool $writing = false,
    ) {}
}

final class TimedOut extends RuntimeException {}

// Suspend only for operations which explicitly opt into this convention.
function waitFor(WaitFor $wait): void
{
    if (Fiber::getCurrent() !== null) {
        Fiber::suspend($wait);
        return;
    }
    $left = max(0, (int) ceil(($wait->until - hrtime(true)) / 1000));
    if ($wait->stream === null) {
        usleep($left);
        return;
    }
    $read = $wait->writing ? [] : [$wait->stream];
    $write = $wait->writing ? [$wait->stream] : [];
    $except = null;
    if (!stream_select($read, $write, $except, 0, $left)) {
        throw new TimedOut();
    }
}

function lookup(string $token, int $port): string
{
    if ($port <= 0 || $port > 65535) {
        throw new RuntimeException('Start the local echo fixture first');
    }
    $until = hrtime(true) + 500_000_000;
    $socket = @stream_socket_client('tcp://127.0.0.1:'.$port, $errno, $error, 0.5,
        STREAM_CLIENT_CONNECT | STREAM_CLIENT_ASYNC_CONNECT);
    if (!$socket) {
        throw new RuntimeException('Connect failed');
    }
    try {
        stream_set_blocking($socket, false);
        $pending = $token."\n";
        while ($pending !== '') {
            waitFor(new WaitFor($until, $socket, true));
            $sent = @fwrite($socket, $pending);
            if (!$sent) {
                throw new RuntimeException('Write failed');
            }
            $pending = substr($pending, $sent);
        }
        $reply = '';
        while (strlen($reply) < 65) {
            waitFor(new WaitFor($until, $socket));
            $chunk = @fread($socket, 65 - strlen($reply));
            if ($chunk === false || ($chunk === '' && feof($socket))) {
                throw new RuntimeException('Truncated reply');
            }
            $reply .= $chunk;
        }
        if ($reply !== $token."\n") {
            throw new RuntimeException('Unexpected reply');
        }
        return $token;
    } finally {
        fclose($socket);
    }
}

final readonly class App
{
    public string $boot;
    private int $port;

    public function __construct()
    {
        $this->boot = bin2hex(random_bytes(6));
        $this->port = (int) getenv('RC2_BACKEND_PORT');
    }

    /** @return array{int,string} */
    public function handle(Input $input): array
    {
        $answer = ['message' => 'Hello, World!'];
        switch ($input->path) {
            case '/json':
                break;
            case '/timer':
                waitFor(new WaitFor(hrtime(true) + 20_000_000));
                break;
            case '/blocking':
                usleep(20_000);
                break;
            case '/io':
            case '/check':
                $key = hash('sha256', $input->header('X-Probe')."\0".$input->body);
                $result = lookup($key, $this->port);
                if ($input->path === '/check') {
                    // Read inputs again after multiple suspension points.
                    $answer = [
                        'boot' => $this->boot,
                        'method' => $input->method,
                        'peer' => $input->peer,
                        'query' => $input->query,
                        'label' => $input->header('X-Probe'),
                        'hash' => hash('sha256', $input->body),
                        'result' => $result,
                    ];
                }
                break;
            case '/cpu':
                $value = 'phrust';
                for ($i = 0; $i < 750; ++$i) {
                    $value = hash('sha256', $value, true);
                }
                $answer = ['digest' => bin2hex($value)];
                break;
            case '/exception':
                waitFor(new WaitFor(hrtime(true) + 3_000_000));
                throw new RuntimeException('Test failure after suspension');
            case '/state':
                $opcache = function_exists('opcache_get_status') ? opcache_get_status(false) : false;
                $answer = ['boot' => $this->boot, 'pid' => getmypid(),
                    'zts' => PHP_ZTS, 'php' => PHP_VERSION,
                    'opcache' => $opcache['opcache_enabled'] ?? false,
                    'jit' => $opcache['jit']['on'] ?? false,
                    'session_api' => function_exists('session_start'),
                    'header_api' => function_exists('header'),
                    'streams' => count(get_resources('stream')), 'heap' => memory_get_usage()];
                break;
            default:
                return [404, '{"error":"unknown route"}'];
        }
        return [200, json_encode($answer, JSON_THROW_ON_ERROR)];
    }
}

function failure(Throwable $e): array
{
    return $e instanceof TimedOut
        ? [504, '{"error":"upstream timeout"}']
        : [500, '{"error":"handler failed"}'];
}
