<?php
header('Content-Type: text/plain; charset=utf-8');
printf("memory_limit=%s max_execution_time=%s precision=%s\n",
    ini_get('memory_limit'), ini_get('max_execution_time'), ini_get('precision'));
