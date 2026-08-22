<?php
/**
 * Refuses to boot unless phrust says this is worker mode.
 *
 * This is the shape a resident application actually uses — mcube's Magento
 * worker does exactly this — and it is checked at BOOT, before the loop, not
 * inside the handler. A marker that only appears per request is invisible here,
 * and the script returns before reaching its loop: the child then exits
 * immediately and the zygote respawns it forever, with no error anywhere.
 */
if (($_SERVER['PHRUST_WORKER'] ?? null) !== '1') {
    http_response_code(500);
    echo "refused: not worker mode\n";
    return;
}

$bootId = bin2hex(random_bytes(6));

while (phrust_handle_request(static function () use ($bootId): void {
    header('Content-Type: text/plain; charset=utf-8');
    printf("booted=ok boot_id=%s\n", $bootId);
})) {
}
