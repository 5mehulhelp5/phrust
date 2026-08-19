<?php
session_start();
$_SESSION['seen'] = ($_SESSION['seen'] ?? 0) + 1;
$_SESSION['secret'] = $_SESSION['secret'] ?? ('secret-for-' . substr(session_id(), 0, 6));
echo 'sid=' . session_id() . "\n";
echo 'seen=' . $_SESSION['seen'] . "\n";
echo 'secret=' . $_SESSION['secret'];
