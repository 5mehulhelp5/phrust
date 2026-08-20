<?php
// Declares a function AND a class at top level, and records whether it can see
// anything left behind by a previous request. Under php-fpm this is ordinary
// code; it is exactly what a reused child breaks without a request cycle.
function phrust_worker_helper(): string
{
    return 'ok';
}

class PhrustWorkerFixture
{
    public const MARK = 'declared';
}

$leaked = isset($GLOBALS['phrust_leak_marker']) ? 'LEAKED' : 'fresh';
$GLOBALS['phrust_leak_marker'] = true;

echo 'pid=', getmypid(),
     ' state=', $leaked,
     ' fn=', phrust_worker_helper(),
     ' class=', PhrustWorkerFixture::MARK;
