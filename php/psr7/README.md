# Phrust PSR-7 worker

This optional Composer package adapts Phrust workers to PSR-7 using Guzzle
PSR-7 3.x. It has no dependency on the Phrust cache package. It is local to
the RC2 branch.

In your application, register this checkout as a local path repository.
Replace the path with the absolute path to the checkout on your machine.

```sh
composer config repositories.phrust-psr7 path /path/to/phrust/php/psr7
composer require 'phrust/psr7:@dev'
```

Save the following as `public/worker.php`.

```php
<?php
use GuzzleHttp\Psr7\Response;
use Phrust\Psr7\Worker;
use Psr\Http\Message\ServerRequestInterface;

require dirname(__DIR__).'/vendor/autoload.php';

Worker::run(static function (ServerRequestInterface $request): Response {
    return new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'method' => $request->getMethod(),
        'path' => $request->getUri()->getPath(),
        'query' => $request->getQueryParams(),
    ], JSON_THROW_ON_ERROR));
});
```

For a PSR-15 application use `Worker::run($handler->handle(...))`.
Configure the worker, then start Phrust with `phrust serve --config phrust.toml`.

```toml
[php]
docroot = "/srv/app/public"
worker = "/srv/app/public/worker.php"

[pool]
mode = "worker"
request_format = "native"
children = 4
```

Restart with `--request-format cgi` to use PHP's normal CGI input on the
same script. For a custom loop, call `Worker::request($input)` inside
the callback and `Worker::emit($response, $request->getMethod())` before
returning. Always run application-specific cleanup in your own handler.

## Behavior

- Native mode keeps repeated header values. CGI mode inherits PHP's
  flattened header representation. The URI uses the HTTP connection's
  authority. Resolve TLS and trusted proxies in application middleware.
- PHP parses queries, cookies, POST forms and multipart uploads. The adapter
  normalizes nested files and passes through upload errors. Finish using
  upload temporary files within the callback. Disabling
  `enable_post_data_reading` disables automatic form and file population.
- The body is buffered and copied into a PSR-7 stream. For multipart
  requests, PHP can consume the CGI input while parsing it. Native mode
  retains the raw body. JSON is left to application middleware.
- The response retains status and multiple header lines including cookies.
  Phrust controls HTTP framing. HEAD, 204, 205 and 304 responses omit the
  body. Response streams are read in chunks into Phrust's response buffer.
  This API does not add network streaming, protocol upgrades or async I/O.

For the contract see the [PSR-7 specification](https://www.php-fig.org/psr/psr-7/).
