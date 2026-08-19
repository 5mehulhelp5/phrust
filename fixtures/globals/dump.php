<?php
header('X-Phrust: yes');
http_response_code(201);

echo implode("\n", [
    'method='     . ($_SERVER['REQUEST_METHOD']  ?? '-'),
    'uri='        . ($_SERVER['REQUEST_URI']     ?? '-'),
    'query='      . ($_SERVER['QUERY_STRING']    ?? '-'),
    'script='     . ($_SERVER['SCRIPT_NAME']     ?? '-'),
    'proto='      . ($_SERVER['SERVER_PROTOCOL'] ?? '-'),
    'software='   . ($_SERVER['SERVER_SOFTWARE'] ?? '-'),
    'remote='     . ($_SERVER['REMOTE_ADDR']     ?? '-'),
    'ctype='      . ($_SERVER['CONTENT_TYPE']    ?? '-'),
    'hdr='        . ($_SERVER['HTTP_X_TEST']     ?? '-'),
    'get.a='      . ($_GET['a']                  ?? '-'),
    'get.b='      . ($_GET['b']                  ?? '-'),
    'post.name='  . ($_POST['name']              ?? '-'),
    'cookie.sid=' . ($_COOKIE['sid']             ?? '-'),
    'files='      . (implode(',', array_keys($_FILES)) ?: '-'),
    'file.name='  . ($_FILES['upload']['name'] ?? '-'),
    'file.body='  . (isset($_FILES['upload']['tmp_name']) && is_readable($_FILES['upload']['tmp_name'])
                       ? trim(file_get_contents($_FILES['upload']['tmp_name'])) : '-'),
    'post.field=' . ($_POST['field'] ?? '-'),
]);
