<?php
declare(strict_types=1);

require dirname(__DIR__).'/app.php';

$enabled = function_exists('phrust_amphp_concurrency');
$slots = $enabled ? phrust_amphp_concurrency() : 1;
if ($enabled) {
    require __DIR__.'/vendor/autoload.php';
    require __DIR__.'/AmpScheduler.php';
}

$handler = new readonly class($enabled, $slots) {
    public function __construct(private bool $enabled, private int $slots) {}

    public function handle(Input $input): array
    {
        if ($input->path === '/wait') {
            if ($this->enabled) {
                Amp\delay(0.020);
            } else {
                usleep(20_000);
            }
        }
        return [200, json_encode(['amphp' => $this->enabled, 'slots' => $this->slots], JSON_THROW_ON_ERROR)];
    }
};

if ($enabled) {
    (new AmpScheduler($slots, $handler->handle(...)))->run();
} else {
    require dirname(__DIR__).'/native.php';
}
