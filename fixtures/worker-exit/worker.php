<?php

// A worker whose handler ends requests the way most PHP does: with exit(), or
// by throwing. Only the uncaught exception should retire this worker.
//
//   /?end=return     finish normally
//   /?end=exit       exit(), as wp_redirect() and Symfony's Runtime do
//   /?end=throw      an uncaught exception

$bootId = bin2hex(random_bytes(6));
$served = 0;

$handler = static function () use ($bootId, &$served): void {
    ++$served;
    echo "boot={$bootId} served={$served}\n";

    match ($_GET['end'] ?? 'return') {
        'exit' => exit,
        'throw' => throw new RuntimeException('handler blew up'),
        default => null,
    };
};

while (phrust_handle_request($handler)) {
}
