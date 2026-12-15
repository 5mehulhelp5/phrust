<?php
declare(strict_types=1);

namespace App\Http;

use Kinetis\Http\Attributes\Get;
use Kinetis\Http\Responses\JsonResponse;
use Kinetis\Http\Responses\PlainTextResponse;
use Psr\Http\Message\ResponseInterface;

final class HelloController
{
    #[Get('/plaintext')]
    public function text(): ResponseInterface
    {
        return PlainTextResponse::create('Hello, World!');
    }

    #[Get('/json')]
    public function json(): ResponseInterface
    {
        return JsonResponse::create(['message' => 'Hello, World!']);
    }
}
