<?php
// A handler that declares a function at top level. Legal PHP, and fine under
// php-fpm where each request is a fresh process state — but a reused phrust
// child executes this file again with the function already in PHP's function
// table.
function this_handler_declares_a_function(): string
{
    return 'ok';
}

echo 'pid=' . getmypid() . ' ' . this_handler_declares_a_function();
