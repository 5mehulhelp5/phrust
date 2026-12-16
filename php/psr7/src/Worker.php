<?php
declare(strict_types=1);

namespace Phrust\Psr7;

use GuzzleHttp\Psr7\ServerRequest;
use GuzzleHttp\Psr7\Uri;
use Phrust\Request;
use Psr\Http\Message\ResponseInterface;
use Psr\Http\Message\ServerRequestInterface;

/** HTTP/1.1 worker bridge. The caller owns application and middleware resets. */
final class Worker
{
    /** @param callable(ServerRequestInterface): ResponseInterface $handler */
    public static function run(callable $handler): void
    {
        $dispatch = static function (?Request $input = null) use ($handler): void {
            $request = self::request($input);
            self::emit($handler($request), $request->getMethod());
        };
        while (phrust_handle_request($dispatch)) {
        }
    }

    /** Build the PSR-7 message inside the callback, before PHP recycles the input. */
    public static function request(?Request $input = null): ServerRequestInterface
    {
        if ($input === null) {
            $request = ServerRequest::fromGlobals();
            // The default Guzzle stream opens php://input lazily. Snapshot it now.
            $request = $request->withBody(\GuzzleHttp\Psr7\Utils::streamFor(file_get_contents('php://input')));
        } else {
            $server = $input->serverParams() + $_SERVER;
            // Keep individual header fields, including repeated values. Scheme and
            // peer are local transport facts. Proxy policy belongs to middleware.
            $headers = [];
            foreach ($input->headers() as [$name, $value]) {
                $headers[strtolower($name)][] = $value;
            }
            $uri = Uri::fromParts([
                'scheme' => 'http',
                'host' => $server['SERVER_NAME'],
                'port' => (int) $server['SERVER_PORT'],
                'path' => $input->path(),
                'query' => $input->queryString(),
            ]);
            $request = new ServerRequest($input->method(), $uri, $headers, $input->body(), '1.1', $server);
            if ($_GET) {
                $request = $request->withQueryParams($_GET);
            }
            if ($_COOKIE) {
                $request = $request->withCookieParams($_COOKIE);
            }
            if ($_FILES) {
                $request = $request->withUploadedFiles(ServerRequest::normalizeFiles($_FILES));
            }
        }

        $type = strtolower(trim(explode(';', $request->getHeaderLine('Content-Type'), 2)[0]));
        $form = $request->getMethod() === 'POST'
            && in_array($type, ['application/x-www-form-urlencoded', 'multipart/form-data'], true);
        return $request->withParsedBody($form ? $_POST : null);
    }

    /** Emit through Phrust's buffered SAPI. Phrust supplies HTTP framing. */
    public static function emit(ResponseInterface $response, string $method): void
    {
        $status = $response->getStatusCode();
        if ($status < 200 || $status > 599) {
            throw new \InvalidArgumentException('A final HTTP response is required');
        }
        $skip = ['content-length', 'transfer-encoding', 'connection', 'keep-alive',
            'proxy-connection', 'te', 'trailer', 'upgrade'];
        foreach (explode(',', $response->getHeaderLine('Connection')) as $name) {
            $skip[] = strtolower(trim($name));
        }
        foreach ($response->getHeaders() as $name => $values) {
            if (in_array(strtolower($name), $skip, true)) {
                continue;
            }
            foreach ($values as $value) {
                header($name.': '.$value, false);
            }
        }
        // Location can change the SAPI status. Apply the PSR status last.
        http_response_code($status);
        if ($method === 'HEAD' || in_array($status, [204, 205, 304], true)) {
            return;
        }
        $body = $response->getBody();
        if ($body->isSeekable()) {
            $body->rewind();
        }
        while (!$body->eof()) {
            $chunk = $body->read(65536);
            if ($chunk === '' && !$body->eof()) {
                throw new \RuntimeException('Response stream stopped making progress');
            }
            echo $chunk;
        }
    }
}
