<?php
$GLOBALS['phrust_requests']++;
printf(
    "boot_id=%s pid=%d req_in_child=%d php=%s\n",
    $GLOBALS['phrust_boot_id'],
    getmypid(),
    $GLOBALS['phrust_requests'],
    PHP_VERSION
);
