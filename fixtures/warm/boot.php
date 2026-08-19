<?php
// Stands in for a framework bootstrap: expensive, and run exactly once.
$GLOBALS['phrust_boot_id'] = bin2hex(random_bytes(8));
$GLOBALS['phrust_requests'] = 0;
usleep(300000); // 300ms, roughly a small Symfony boot
