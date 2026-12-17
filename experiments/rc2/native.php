<?php
declare(strict_types=1);

$handle = static function (Phrust\Request $r) use ($handler): void {
    try {
        [$code, $body] = $handler->handle(new Input(
            $r->method(), $r->path(), $r->queryString(), $r->headers(), $r->body(), $r->remoteAddress(),
        ));
    } catch (Throwable $e) {
        [$code, $body] = failure($e);
    }
    http_response_code($code);
    header('Content-Type: application/json');
    echo $body;
};
while (phrust_handle_native_request($handle)) {}
