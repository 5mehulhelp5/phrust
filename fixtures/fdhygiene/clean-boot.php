<?php
// A boot script that opens no sockets. Files are fine: they are not a shared
// protocol stream, and every child gets its own offset on reopen.
$GLOBALS['phrust_config'] = ['warm' => true, 'items' => range(1, 1000)];
