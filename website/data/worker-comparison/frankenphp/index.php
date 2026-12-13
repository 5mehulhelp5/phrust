<?php
$boot = bin2hex(random_bytes(4));
$visit = static function () use ($boot) {
    session_start();
    $_SESSION['visits'] ??= 0;
    echo $boot, ' ', ++$_SESSION['visits'];
};

while (frankenphp_handle_request($visit)) {}
