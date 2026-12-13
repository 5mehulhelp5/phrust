<?php

declare(strict_types=1);

namespace Phrust;

/** Laravel calls read/write directly, bypassing PHP's native save handler. */
final class LaravelSessionHandler implements \SessionHandlerInterface
{
    public function __construct(private readonly int $seconds)
    {
        if ($seconds < 1) {
            throw new \InvalidArgumentException('Session lifetime must be positive');
        }
    }

    public function open(string $path, string $name): bool
    {
        return true;
    }

    public function read(string $id): string
    {
        return \phrust_session_read($id) ?? '';
    }

    public function write(string $id, string $data): bool
    {
        // Laravel ignores a false return. Surface a failed save to the app.
        if (!\phrust_session_write($id, $data, $this->seconds)) {
            throw new \RuntimeException('Unable to persist the Laravel session');
        }

        return true;
    }

    public function destroy(string $id): bool
    {
        if (!\phrust_session_destroy($id)) {
            throw new \RuntimeException('Unable to destroy the Laravel session');
        }

        return true;
    }

    public function close(): bool
    {
        return \phrust_session_close();
    }

    public function gc(int $max_lifetime): int
    {
        // Both backends collect expired entries during normal writes.
        return 0;
    }
}
