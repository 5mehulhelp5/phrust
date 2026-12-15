<?php
declare(strict_types=1);

// Local HTTP/1.1 fixture for GET requests on loopback. No proxy or upload support.
use Kinetis\Http\TrustedProxies;
use Kinetis\Runtime\HttpStartup;
use Kinetis\Runtime\RuntimeAdapterInterface;
use Kinetis\Runtime\SapiClientConnection;
use Kinetis\Runtime\SuperglobalsBridge;
use Nyholm\Psr7\ServerRequest;
use Nyholm\Psr7Server\ServerRequestCreator;
use Phrust\Request;
use Revolt\EventLoop;

require __DIR__.'/vendor/autoload.php';

final readonly class LocalAdapter implements RuntimeAdapterInterface
{
    public function __construct(private TrustedProxies $proxies, private string $mode) {}

    public function collectsCyclesAfterRequest(): bool
    {
        return true;
    }

    public function run(callable $handler): void
    {
        $loop = match ($this->mode) {
            'native' => 'phrust_handle_native_request',
            'franken-lite' => 'frankenphp_handle_request',
            'standard', 'cgi-lite' => 'phrust_handle_request',
        };
        $respond = $this->mode === 'standard'
            ? fn() => SuperglobalsBridge::handle($handler, $this->proxies)
            : static function (?Request $input = null) use ($handler): void {
                if ($input === null) {
                    $method = $_SERVER['REQUEST_METHOD'];
                    $headers = ServerRequestCreator::getHeadersFromServer($_SERVER);
                    $uri = 'http://'.$_SERVER['HTTP_HOST'].$_SERVER['REQUEST_URI'];
                    $body = file_get_contents('php://input');
                    $remote = $_SERVER['REMOTE_ADDR'];
                } else {
                    $method = $input->method();
                    $headers = [];
                    foreach ($input->headers() as [$key, $value]) {
                        $headers[strtolower($key)][] = $value;
                    }
                    $uri = 'http://'.$input->header('host').$input->path();
                    if ($input->queryString() !== '') {
                        $uri .= '?'.$input->queryString();
                    }
                    $body = $input->body();
                    $remote = $input->remoteAddress();
                }
                $request = new ServerRequest($method, $uri, $headers, $body, '1.1', [
                    'REMOTE_ADDR' => $remote,
                ]);
                if ($_GET) {
                    $request = $request->withQueryParams($_GET);
                }
                if ($_COOKIE) {
                    $request = $request->withCookieParams($_COOKIE);
                }
                SuperglobalsBridge::emit($handler($request, new SapiClientConnection()));
            };

        while ($loop($respond)) {
            // Give Revolt the same opportunity to run pending work on both paths.
            $suspension = EventLoop::getSuspension();
            EventLoop::defer($suspension->resume(...));
            $suspension->suspend();
        }
    }
}

HttpStartup::assemble(__DIR__, static fn(TrustedProxies $proxies) =>
    new LocalAdapter($proxies, $mode)
)->serve();
