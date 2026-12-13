<?php

declare(strict_types=1);

namespace Phrust;

use DateInterval;
use DateTimeImmutable;
use Psr\SimpleCache\CacheInterface;

final class SimpleCache implements CacheInterface
{
    private function key(mixed $key): string
    {
        if (!is_string($key) || $key === '' || strlen($key) > 470 || strpbrk($key, '{}()/\@:') !== false) {
            throw new InvalidKey('Expected a non-empty PSR-16 key of at most 470 bytes');
        }

        return $key;
    }

    public function get(string $key, mixed $default = null): mixed
    {
        return Cache::get($this->key($key), $default);
    }

    public function set(string $key, mixed $value, int|DateInterval|null $ttl = null): bool
    {
        if ($ttl instanceof DateInterval) {
            $now = new DateTimeImmutable();
            $ttl = $now->add($ttl)->getTimestamp() - $now->getTimestamp();
        }
        if ($ttl !== null && $ttl <= 0) {
            return $this->delete($key);
        }

        return Cache::set($this->key($key), $value, $ttl ?? 0);
    }

    public function delete(string $key): bool
    {
        $id = $this->key($key);

        return Cache::delete($id) || !Cache::has($id);
    }

    public function clear(): bool
    {
        return \phrust_cache_clear();
    }

    public function has(string $key): bool
    {
        return Cache::has($this->key($key));
    }

    public function getMultiple(iterable $keys, mixed $default = null): iterable
    {
        $values = [];
        foreach ($keys as $key) {
            $values[$this->key($key)] = $this->get($key, $default);
        }

        return $values;
    }

    public function setMultiple(iterable $values, int|DateInterval|null $ttl = null): bool
    {
        $ok = true;
        foreach ($values as $key => $value) {
            // PHP converts numeric string keys to integers in arrays.
            $ok = $this->set((string) $key, $value, $ttl) && $ok;
        }

        return $ok;
    }

    public function deleteMultiple(iterable $keys): bool
    {
        $ok = true;
        foreach ($keys as $key) {
            $ok = $this->delete($this->key($key)) && $ok;
        }

        return $ok;
    }
}
