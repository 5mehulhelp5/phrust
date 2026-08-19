<?php
// A request touches a small slice of the booted heap, as a real one does.
$catalog = $GLOBALS['catalog'];
$total = 0;
for ($i = 0; $i < 50; $i++) {
    $product = $catalog[($i * 977) % count($catalog)];
    $total += $product->attributes['size'];
}
printf("pid=%d touched=%d rss=%d\n", getmypid(), $total, memory_get_usage(true));
