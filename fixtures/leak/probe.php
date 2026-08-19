<?php
// Reports PHP's own heap usage and the size of the superglobals. If the leak
// lives in PHP's heap, memory_get_usage() sees it; if it were in phrust's Rust
// or C allocations, it would not.
printf(
    "php_heap=%d server_entries=%d get=%d post=%d cookie=%d files=%d\n",
    memory_get_usage(false),
    count($_SERVER),
    count($_GET), count($_POST), count($_COOKIE), count($_FILES)
);
