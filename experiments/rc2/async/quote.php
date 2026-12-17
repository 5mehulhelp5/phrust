<?php
declare(strict_types=1);

require dirname(__DIR__).'/app.php';
require __DIR__.'/vendor/autoload.php';
require __DIR__.'/AmpScheduler.php';

// One immutable price list per worker. Amounts are in minor units.
$prices = ['EUR' => 1200, 'PLN' => 5100];

$handle = static function (Input $request) use ($prices): array {
    $currency = $request->header('X-Currency');
    if (!isset($prices[$currency])) {
        return [400, '{"error":"Use EUR or PLN"}'];
    }

    // Simulate waiting for a service. Another request can run here.
    Amp\delay($currency === 'EUR' ? 0.020 : 0.005);

    return [200, json_encode([
        'currency' => $currency,
        'amount' => $prices[$currency],
    ], JSON_THROW_ON_ERROR)];
};

(new AmpScheduler(phrust_amphp_concurrency(), $handle))->run();
