<?php
/**
 * Stands in for Magento's static.php: generates an asset that was not on disk.
 *
 * This is developer-mode work and must not run inside a resident worker holding
 * a booted application, which is the whole point of giving it its own pool.
 */
header('Content-Type: text/plain; charset=utf-8');
printf("who=fallback pid=%d resource=%s\n", getmypid(), $_GET['resource'] ?? '-');
