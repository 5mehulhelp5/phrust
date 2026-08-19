<?php
// Simulates a framework bootstrap: a global, a class, and an object instance.
$GLOBALS['warm_scalar'] = 'BOOTED';
class WarmService { public int $calls = 0; public function ping(): string { return 'alive'; } }
$GLOBALS['warm_object'] = new WarmService();
