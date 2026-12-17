<?php

declare(strict_types=1);

namespace Phrust;

/**
 * Typed values belong to this versioned namespace. The bucket must be
 * writable only by trusted application code, just like PHP's session store.
 */
final class Cache
{
    public const PREFIX = 'phrust:v1:';

    private static function key(string $key): string
    {
        if ($key === '' || strlen($key) > 480 - strlen(self::PREFIX)) {
            throw new \InvalidArgumentException('Use a cache key of 1 to 470 bytes');
        }

        return self::PREFIX . $key;
    }

    public static function get(string $key, mixed $default = null): mixed
    {
        $raw = \phrust_cache_get(self::key($key));
        if ($raw === null) {
            return $default;
        }

        // Integers stay in decimal form for native atomic operations.
        if (str_starts_with($raw, 's')) {
            return unserialize(substr($raw, 1));
        }

        return (string) (int) $raw === $raw ? (int) $raw : $default;
    }

    public static function has(string $key): bool
    {
        return \phrust_cache_get(self::key($key)) !== null;
    }

    private static function encode(mixed $value): string
    {
        return is_int($value) ? (string) $value : 's' . serialize($value);
    }

    public static function set(string $key, mixed $value, int $ttl = 300): bool
    {
        return \phrust_cache_set(self::key($key), self::encode($value), $ttl);
    }

    public static function add(string $key, mixed $value, int $ttl = 300): bool
    {
        return \phrust_cache_add(self::key($key), self::encode($value), $ttl);
    }

    public static function increment(string $key, int $delta = 1, int $ttl = 300): int
    {
        return \phrust_cache_increment(self::key($key), $delta, $ttl);
    }

    public static function touch(string $key, int $ttl): bool
    {
        return \phrust_cache_touch(self::key($key), $ttl);
    }

    public static function delete(string $key): bool
    {
        return \phrust_cache_delete(self::key($key));
    }

    /** Concurrent misses can run the callback more than once. */
    public static function remember(string $key, int $ttl, callable $load): mixed
    {
        $miss = new \stdClass();
        $value = self::get($key, $miss);
        if ($value === $miss) {
            $value = $load();
            self::set($key, $value, $ttl);
        }

        return $value;
    }
}
