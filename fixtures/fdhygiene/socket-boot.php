<?php
// A boot script that leaves a connected socket open. This is what a framework
// does when it opens a database or cache connection during bootstrap - every
// forked child would inherit this same descriptor and corrupt the others'
// protocol streams.
$GLOBALS['phrust_test_pair'] = stream_socket_pair(STREAM_PF_UNIX, STREAM_SOCK_STREAM, 0);
