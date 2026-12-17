<?php
declare(strict_types=1);
require __DIR__.'/app.php';

// The only SAPI request is this script. No handler gets a mutable global
// request, a borrowed native request, or access to the scheduler's reply ID.
final class Scheduler
{
    /** @var array<int, array{Fiber, WaitFor}> */
    private array $waiting = [];
    private int $peak = 0;
    private int $served = 0;
    private bool $closed = false;
    private readonly Closure $handler;

    public function __construct(private readonly int $slots, App $app)
    {
        $this->handler = $app->handle(...);
    }

    private function advance(int $id, Fiber $fiber, ?Input $input = null, bool $timeout = false): void
    {
        try {
            if ($input !== null) {
                $wait = $fiber->start($input);
            } elseif ($timeout) {
                $wait = $fiber->throw(new TimedOut());
            } else {
                $wait = $fiber->resume();
            }
            if (!$fiber->isTerminated()) {
                if (!$wait instanceof WaitFor) {
                    throw new LogicException('Unsupported suspension');
                }
                $this->waiting[$id] = [$fiber, $wait];
                return;
            }
            [$code, $json] = $fiber->getReturn();
        } catch (Throwable $e) {
            [$code, $json] = failure($e);
        }
        unset($this->waiting[$id]);
        rc2_reply($id, $code, $json);
        ++$this->served;
    }

    private function accept(int $micros): void
    {
        $job = rc2_poll($micros);
        if ($job === false) {
            $this->closed = true;
        } elseif (is_array($job)) {
            $this->peak = max($this->peak, count($this->waiting) + 1);
            $input = new Input($job['method'], $job['path'], $job['query'],
                $job['headers'], $job['body'], $job['peer']);
            $this->advance($job['id'], new Fiber($this->handler), $input);
        }
    }

    public function run(): void
    {
        while (!$this->closed || $this->waiting) {
            if (!$this->waiting) {
                $this->accept(-1); // Sleep on the HTTP queue while idle.
                continue;
            }

            $read = $write = [];
            $earliest = PHP_INT_MAX;
            foreach ($this->waiting as $id => [, $wait]) {
                $earliest = min($earliest, $wait->until);
                if ($wait->stream !== null) {
                    if ($wait->writing) {
                        $write[$id] = $wait->stream;
                    } else {
                        $read[$id] = $wait->stream;
                    }
                }
            }
            $room = !$this->closed && count($this->waiting) < $this->slots;
            $micros = max(0, min(999999, (int) ceil(($earliest - hrtime(true)) / 1000)));
            $io = $read || $write;
            if ($io) {
                // stream_select preserves array keys, which identify the owning Fiber.
                $except = null;
                if (stream_select($read, $write, $except, 0, $room ? 0 : $micros) === false) {
                    throw new RuntimeException('Stream selection failed');
                }
            } elseif (!$room && $micros) {
                usleep($micros);
            }
            $now = hrtime(true);
            $progress = false;
            foreach ($this->waiting as $id => [$fiber, $wait]) {
                $expired = $now >= $wait->until;
                if ($expired || isset($read[$id]) || isset($write[$id])) {
                    $this->advance($id, $fiber, null, $expired && $wait->stream !== null);
                    $progress = true;
                }
            }
            // Never block on admission while the pool is full. When waiting
            // on both the Condvar and sockets, check sockets every 500 µs.
            if ($room) {
                $this->accept($progress ? 0 : ($io ? min($micros, 500) : $micros));
            }
        }
        error_log(json_encode(['served' => $this->served, 'peak' => $this->peak]));
    }
}

(new Scheduler((int) (getenv('RC2_SLOTS') ?: 1), new App()))->run();

if (getenv('RC2_CHECK_BRIDGE') === '1') {
    // The health check already consumed reply 1. Reusing the ID must fail.
    $rejected = static function (Closure $attempt): void {
        try {
            $attempt();
        } catch (Error) {
            return;
        }
        throw new LogicException('Bridge accepted an invalid operation');
    };
    $rejected(static fn() => rc2_reply(1, 200, '{}'));
    (new Fiber(static fn() => $rejected(static fn() => rc2_poll(0))))->start();
    error_log('bridge checks passed');
}
