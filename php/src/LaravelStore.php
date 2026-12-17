<?php

declare(strict_types=1);

namespace Phrust;

use Illuminate\Contracts\Cache\Store;

final class LaravelStore implements Store
{
    public function get($key)
    {
        return Cache::get($key);
    }

    public function many(array $keys)
    {
        $values = [];
        foreach ($keys as $key) {
            $values[$key] = $this->get($key);
        }

        return $values;
    }

    public function put($key, $value, $seconds)
    {
        return $seconds > 0 ? Cache::set($key, $value, $seconds) : $this->forget($key);
    }

    public function add($key, $value, $seconds)
    {
        return $seconds > 0 && Cache::add($key, $value, $seconds);
    }

    public function putMany(array $values, $seconds)
    {
        $ok = true;
        foreach ($values as $key => $value) {
            $ok = $this->put((string) $key, $value, $seconds) && $ok;
        }

        return $ok;
    }

    public function increment($key, $value = 1)
    {
        return Cache::increment($key, $value, 0);
    }

    public function decrement($key, $value = 1)
    {
        return $this->increment($key, -$value);
    }

    public function forever($key, $value)
    {
        return Cache::set($key, $value, 0);
    }

    public function touch($key, $seconds)
    {
        return $seconds > 0 ? Cache::touch($key, $seconds) : $this->forget($key);
    }

    public function forget($key)
    {
        return Cache::delete($key);
    }

    public function flush()
    {
        return \phrust_cache_clear();
    }

    public function getPrefix()
    {
        return Cache::PREFIX;
    }
}
