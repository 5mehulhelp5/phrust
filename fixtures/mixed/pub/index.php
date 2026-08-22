<?php
// Never executed under worker mode: the worker script answers instead. It has
// to exist so the document root resolves.
printf("who=front-controller pid=%d\n", getmypid());
