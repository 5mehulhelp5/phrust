<?php
// A boot script that fails. The server must refuse to start rather than
// serve traffic from a half-booted zygote.
this_function_does_not_exist();
