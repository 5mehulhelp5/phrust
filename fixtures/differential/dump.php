<?php
// Dumps every request variable in a canonical, diffable form.
$out = [];

foreach ($_SERVER as $key => $value) {
    if (is_scalar($value)) {
        $out[] = "SERVER.$key=$value";
    }
}
foreach (['GET' => $_GET, 'POST' => $_POST, 'COOKIE' => $_COOKIE] as $name => $bag) {
    foreach ($bag as $key => $value) {
        $out[] = "$name.$key=" . (is_scalar($value) ? $value : json_encode($value));
    }
}
foreach ($_FILES as $key => $file) {
    foreach (['name', 'type', 'size', 'error'] as $part) {
        $out[] = "FILES.$key.$part=" . ($file[$part] ?? '');
    }
    $out[] = "FILES.$key.contents=" . (is_readable($file['tmp_name'] ?? '')
        ? trim(file_get_contents($file['tmp_name'])) : '');
}

sort($out);
header('X-Diff: yes');
echo implode("\n", $out);
