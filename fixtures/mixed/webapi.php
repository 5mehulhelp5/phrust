<?php
/**
 * A second resident worker, for a different area of the same application.
 *
 * Magento needs one per area — storefront, REST, admin — because an area is
 * bound for the life of the process. Which area this one serves comes from the
 * environment, exactly as mcube reads MCUBE_AREA.
 */
$bootId = bin2hex(random_bytes(4));
$area = getenv('PHRUST_TEST_AREA') ?: 'unset';

while (phrust_handle_request(static function () use ($bootId, $area): void {
    header('Content-Type: text/plain; charset=utf-8');
    printf("who=webapi area=%s pid=%d boot=%s uri=%s\n",
        $area, getmypid(), $bootId, $_SERVER['REQUEST_URI'] ?? '-');
})) {
}
