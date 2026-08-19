<?php
$scalar = $GLOBALS['warm_scalar'] ?? 'SCALAR_GONE';
$class   = class_exists('WarmService', false) ? 'CLASS_PRESENT' : 'CLASS_GONE';
$object  = isset($GLOBALS['warm_object']) && $GLOBALS['warm_object'] instanceof WarmService
    ? 'OBJECT_' . $GLOBALS['warm_object']->ping()
    : 'OBJECT_GONE';
echo "$scalar $class $object";
