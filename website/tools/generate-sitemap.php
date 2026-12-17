<?php
declare(strict_types=1);

require_once __DIR__.'/../src/site.php';

$target = ROOT.'/data/sitemap.xml';
$xml = sitemap();
$temp = tempnam(dirname($target), 'sitemap-');
if (!$temp || file_put_contents($temp, $xml) !== strlen($xml)
    || !chmod($temp, 0644) || !rename($temp, $target)) {
    throw new RuntimeException('Failed to publish sitemap');
}
echo substr_count($xml, '<loc>')." canonical URLs written to data/sitemap.xml\n";
