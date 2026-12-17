<?php
declare(strict_types=1);

use Revolt\EventLoop;

// Only this worker's main PHP context owns admission and reply IDs. Revolt schedules
// the handlers and watches sockets, timers and the Rust queue together.
final class AmpScheduler
{
    private int $active = 0;
    private int $peak = 0;
    private int $served = 0;
    private array $completed = [];
    private bool $sleeping = false;
    private readonly Revolt\EventLoop\Suspension $main;

    public function __construct(private readonly int $slots, private readonly Closure $handle)
    {
        $this->main = EventLoop::getSuspension();
    }

    private function wake(): void
    {
        if ($this->sleeping) {
            $this->sleeping = false;
            $this->main->resume();
        }
    }

    private function start(array $job): void
    {
        $id = $job['id'];
        $input = new Input($job['method'], $job['path'], $job['query'],
            $job['headers'], $job['body'], $job['peer']);
        $this->peak = max($this->peak, ++$this->active);
        EventLoop::queue(function () use ($id, $input): void {
            try {
                $reply = ($this->handle)($input);
                if (!is_array($reply) || !is_int($reply[0] ?? null) || $reply[0] < 200 ||
                    $reply[0] > 599 || !is_string($reply[1] ?? null) || strlen($reply[1]) > 65536) {
                    throw new UnexpectedValueException('Invalid lab response');
                }
            } catch (Throwable $e) {
                if (getenv('RC2_SHOW_LOG')) {
                    error_log($e::class.' at '.$e->getFile().' line '.$e->getLine());
                }
                $reply = failure($e);
            }
            $this->completed[$id] = $reply;
            $this->wake();
        });
    }

    public function run(): void
    {
        $stream = rc2_notifications();
        stream_set_blocking($stream, false);
        $watcher = EventLoop::onReadable($stream, function () use ($stream): void {
            // Bytes may coalesce. Always consult the actual queue after a wake.
            if (fread($stream, 8192) === false) {
                throw new RuntimeException('Cannot read queue notification');
            }
            $this->wake();
        });
        $closed = false;
        try {
            while (true) {
                foreach ($this->completed as $id => [$status, $body]) {
                    rc2_reply($id, $status, $body);
                    --$this->active;
                    ++$this->served;
                }
                $this->completed = [];
                while (!$closed && $this->active < $this->slots) {
                    $job = rc2_poll(0);
                    if ($job === false || $job === null) {
                        $closed = $job === false;
                        break;
                    }
                    if (is_array($job)) {
                        $this->start($job);
                        unset($job);
                    }
                }
                if ($closed && !$this->active) {
                    break;
                }
                $this->sleeping = true;
                $this->main->suspend();
            }
        } finally {
            EventLoop::cancel($watcher);
            fclose($stream);
        }
        error_log(json_encode(['served' => $this->served, 'peak' => $this->peak]));
    }
}
