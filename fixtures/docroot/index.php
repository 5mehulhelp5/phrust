<?php
echo "front-controller script=", $_SERVER['SCRIPT_NAME'] ?? '-',
     " path_info=", $_SERVER['PATH_INFO'] ?? '-',
     " uri=", $_SERVER['REQUEST_URI'] ?? '-';
