<?php
// A request that touches the database, as any real page does.
$t0 = microtime(true);
$pdo = new PDO('mysql:host=db;dbname=magento', 'magento', 'magento', [
    PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
]);
$t1 = microtime(true);
$pdo->query('SELECT 1')->fetchColumn();
$t2 = microtime(true);
printf(
    "pid=%d connect=%.2fms query=%.2fms\n",
    getmypid(), ($t1 - $t0) * 1000, ($t2 - $t1) * 1000
);
