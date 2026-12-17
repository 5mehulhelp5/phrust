<?php
return [
    'title' => 'Configuration',
    'lead' => 'A guide to every table in phrust.toml, from the listening address to worker routing, PHP settings and shared sessions. Start with one pool and add the sections your app needs.',
    'sections' => [
        'file' => [
            'A working phrust.toml',
            'Run `phrust init .` in your application to generate a starting file, or save this example beside a `public/index.php`. Start the server from the application directory. The examples below are alternatives or additions to this file. Merge settings into an existing table instead of declaring it twice.',
            ['TOML', <<<'TOML'
[server]
listen = "127.0.0.1:8080"
status_listen = "127.0.0.1:9090"
request_timeout = 60
shutdown_grace = 30

[php]
docroot = "public"
index = "index.php"

[php.directives]
memory_limit = "256M"
display_errors = false

[routing]
discover = true
static_files = true

[pool]
mode = "request-cycle"
children = 4
TOML],
            ['Shell', 'phrust serve --config phrust.toml'],
            'A command-line flag overrides its matching TOML value. For example, `--children 2` changes the main pool for that run. Unknown configuration fields fail startup. Restart the server to apply file changes.',
        ],
        'server' => [
            '[server] Listeners and deadlines',
            'Use a private address behind your reverse proxy. The application and status listeners need different sockets. Addresses are numeric IP and port pairs, such as `127.0.0.1:8080` or `[::1]:8080`.',
            ['Table', [
                ['Setting', 'Default', 'What it controls'],
                ['`listen`', '`"0.0.0.0:8080"`', 'HTTP/1.1 application traffic. The default accepts connections on all IPv4 interfaces. Use loopback for a proxy on the same host.'],
                ['`status_listen`', 'Off', 'Creates a separate, unauthenticated listener for `/health`, `/ready` and `/metrics`. Keep it private.'],
                ['`request_timeout`', '`60` seconds', 'Positive wall-clock limit for PHP work. Include legitimate I/O and cleanup time.'],
                ['`shutdown_grace`', '`30` seconds', 'Time for in-flight work to finish on shutdown. Zero stops immediately. Give the service manager a longer stop timeout.'],
            ]],
            'On timeout the process pool replaces the child and usually returns 502. Direct mode closes the connection. In-process mode returns 504 and requests a PHP interrupt. A blocking native call can delay recovery. A timeout does not undo completed writes.',
        ],
        'php' => [
            '[php] Entry points',
            'Choose exactly one of `docroot` and `handler`. Use the directory for a public web tree, or a single handler for an application that does its own routing. Relative application paths use the server’s working directory.',
            ['Table', [
                ['Setting', 'Default', 'What it controls'],
                ['`docroot`', 'Unset', 'Public directory containing the front controller and assets. Use `"public"` for a typical Laravel or Symfony app and `"pub"` for Magento.'],
                ['`index`', '`"index.php"`', 'Front controller relative to the document root. Also used for directory indexes.'],
                ['`handler`', 'Unset', 'Path to a single PHP script for all requests. Replaces document-root routing.'],
                ['`boot`', 'Unset', 'Optional preload script for `fork-per-request`. Run it once in the parent. Open database and network connections in children.'],
                ['`worker`', 'Unset', 'Required in worker mode. The script boots the app and starts its worker loop. The RC2 AMPHP experiment uses a separate scheduler.'],
                ['`ini_file`', 'PHP discovery', 'Readable main php.ini file. A relative path here resolves beside phrust.toml. The `--php-ini` flag overrides it.'],
                ['`ini`', 'Empty', 'A multiline string of raw PHP INI entries applied at startup. Use PHP’s INI syntax inside the string.'],
            ]],
            'For example, these two sections run a single script in a fresh child with preloaded code.',
            ['TOML', <<<'TOML'
[php]
boot = "bootstrap.php"
handler = "handle.php"

[pool]
mode = "fork-per-request"
TOML],
        ],
        'ini' => [
            '[php.directives] PHP settings',
            'PHP reads the main file and additional scan directories first. Phrust then applies its defaults, the raw `php.ini` string and the values in `[php.directives]` in key order. Per-directory `.user.ini` files can change eligible settings at request time.',
            ['TOML', <<<'TOML'
[php]
docroot = "public"
ini_file = "php.ini"
ini = """
upload_max_filesize=12M
post_max_size=16M
"""

[php.directives]
memory_limit = "256M"
display_errors = false
"opcache.enable" = true
"session.gc_maxlifetime" = 3600
TOML],
            'Quote dotted keys so TOML treats them as a single name. Booleans become 1 or 0. Integers and finite floats are numeric. Use one-line strings for literal text and units. Arrays, nested tables, dates, line breaks and NUL bytes are rejected.',
            'Put repeated settings and INI expressions in a file or raw block. Syntax errors stop startup. An extension-specific name can parse even if that extension is absent. Confirm the effective value with `ini_get()` in a private test request.',
        ],
        'routing' => [
            '[routing] Files and scripts',
            'These rules apply to a document root. Keep private application code outside it. A typical WordPress configuration lets PHP handle the site while serving images directly.',
            ['TOML', <<<'TOML'
[routing]
discover = true
static_files = true
no_execute = ["/wp-content/uploads"]
TOML],
            ['Table', [
                ['Setting', 'Default', 'What it controls'],
                ['`discover`', '`true`', 'Look for files, directory indexes and secondary PHP entry points. Set false to send ordinary paths to the front controller.'],
                ['`static_files`', '`true`', 'Serve ordinary existing assets directly when discovery is enabled. Set false if a proxy owns assets. PHP entry points still resolve.'],
                ['`no_execute`', '`[]`', 'List URL directories where PHP scripts must never run. Include writable upload directories. For Magento use `["/media", "/static"]`.'],
            ]],
        ],
        'fallback' => [
            '[[routing.fallback]] Generated files',
            'Repeat this table for each URL directory that generates missing assets. Phrust checks these rules before ordinary discovery, in declaration order. Put a more specific matching directory first.',
            ['TOML', <<<'TOML'
[[routing.fallback]]
prefix = "/static/"
script = "static.php"
query = "resource"
strip_version = true

[[routing.fallback]]
prefix = "/media/"
script = "get.php"
TOML],
            ['Table', [
                ['Setting', 'Default', 'What it controls'],
                ['`prefix`', 'Required', 'URL directory including leading and trailing slashes.'],
                ['`script`', 'Required', 'Generator script relative to the document root. Existing files are served directly.'],
                ['`query`', 'Omitted', 'Name of the parameter carrying the path after the prefix. Omit if the generator reads the original URI.'],
                ['`strip_version`', '`false`', 'Remove a leading `version…/` segment after the prefix before lookup.'],
            ]],
            'With these rules, `/static/version123/css/app.css` first checks `static/css/app.css`. On a miss, `static.php` gets `resource=css/app.css`. In a process worker deployment, use `pool.fallback_children` to keep this work in a separate request-cycle pool.',
        ],
        'pool' => [
            '[pool] Concurrency and recycling',
            'The main pool sets the number of PHP requests that can run at once. Size it from the memory and CPU cost of a busy worker. This example keeps two application instances warm and recycles each after 5,000 requests or when it reaches the heap threshold.',
            ['TOML', <<<'TOML'
[php]
docroot = "public"
worker = "worker.php"

[pool]
mode = "worker"
children = 2
requests_per_child = 5000
recycle_memory_mib = 192
TOML],
            ['Table', [
                ['Setting', 'Default', 'What it controls'],
                ['`mode`', '`"request-cycle"`', 'Choose `request-cycle` for PHP startup and shutdown on every request, `worker` for a resident application, or `fork-per-request` to fork from a preloaded parent.'],
                ['`children`', '`4`', 'Positive number of PHP processes or, with in-process mode, threads. Regular workers handle one request at a time. AMPHP workers can overlap waits.'],
                ['`requests_per_child`', 'Mode dependent', 'Zero means unlimited. Defaults to zero for worker and request-cycle, one for fork-per-request. Keep the latter at one to preserve a fresh child.'],
                ['`recycle_memory_mib`', 'Off', 'Positive worker-only threshold in MiB. Checks live PHP heap after cleanup. Native allocations and shared memory can raise total usage further.'],
                ['`direct`', '`false`', 'Let worker processes accept connections directly. This bypasses master dispatch, pool routes, fallback pools and graceful draining.'],
                ['`in_process`', '`false`', 'Run worker threads inside Phrust using ZTS PHP. A native crash can stop the whole server.'],
                ['`request_format`', '`"cgi"`', 'RC2. Select `"native"` for workers that accept native input. Standard CGI workers read PHP superglobals.'],
                ['`amphp`', '`false`', 'Experimental in RC2. Requires an AMPHP-aware worker, native input, in-process ZTS threads, a loopback listener and a build with `--features amphp`.'],
                ['`amphp_concurrency`', '`1`', 'From 1 to 32 slots per thread. Set `amphp = true` to activate them. Four children and five slots allow 20 active requests.'],
                ['`preboot`', '`false`', 'Boot the worker once in the parent before forking. Defer connections and store access until a child handles work.'],
                ['`fallback_children`', '`0`', 'Extra request-cycle processes for generated files in worker mode. Zero disables the extra pool.'],
            ]],
            'In-process mode needs `mode = "worker"` and a worker script. It rejects `direct`, `preboot`, `php.boot`, extra routes and nonzero fallback children. Direct mode and preboot apply only to process workers. Leave both off for a first deployment.',
        ],
        'routes' => [
            '[[pool.route]] Additional pools',
            'Use repeated route tables when different URL areas need their own booted application. A routed pool adds workers to the main pool. With two main children and the example below, budget for four PHP workers in total.',
            ['TOML', <<<'TOML'
[[pool.route]]
prefix = "/api"
worker = "api-worker.php"
children = 2

[pool.route.env]
APP_AREA = "api"
TOML],
            ['Table', [
                ['Setting', 'Default', 'What it controls'],
                ['`prefix`', 'Required', 'Must start with /. The longest matching path prefix wins on segment boundaries.'],
                ['`worker`', 'Required', 'Worker script for this pool, independent of the default worker.'],
                ['`children`', '`4`', 'Positive worker count in this pool. It has its own default even if you changed the main pool size.'],
                ['`env`', '`{}`', 'String keys and string values given to the pool before application startup.'],
            ]],
            'The prefix `/api` covers `/api` and `/api/orders`. The path `/apiculture` stays in the default pool. A trailing slash in `/api/` excludes the bare `/api`. Use routed pools with process workers and master dispatch.',
        ],
        'environment' => [
            '[pool.route.env] Pool environment',
            'This optional table belongs to the most recent `[[pool.route]]`. The worker can read `getenv("APP_AREA")` during bootstrap. For one or two values, an inline table such as `env = { APP_AREA = "api" }` inside the route is equivalent. Choose one spelling per route.',
        ],
        'store' => [
            '[store] Shared cache and sessions',
            'Omit this table to disable the store. PHP session cleanup still runs. Adding a store makes the cache available. To use it for PHP sessions as well, add `"session.save_handler" = "phrust"` to your existing PHP directives.',
            ['TOML', <<<'TOML'
[store]
backend = "lmdb"
path = "/var/lib/phrust/my-app"
cache_mib = 64
session_mib = 64
cache_eviction = "reject"
lock_timeout_ms = 2000
TOML],
            ['Table', [
                ['Setting', 'Default', 'What it controls'],
                ['`backend`', 'Required', '`"lmdb"` persists across processes on one host. `"memory"` requires in-process workers and lasts until the server exits.'],
                ['`path`', 'Backend dependent', 'LMDB needs an absolute, private, writable local directory outside the web root. Omit for memory.'],
                ['`cache_mib`', '`64` MiB', 'Positive cache budget. With LMDB this is the map size. Allow headroom for metadata and writes.'],
                ['`session_mib`', '`64` MiB', 'Independent positive session budget. Clearing the cache preserves sessions.'],
                ['`cache_eviction`', '`"reject"`', 'Reject writes when full. Memory also accepts `"earliest-expiry"` for expiring cache entries. Live sessions never participate.'],
                ['`lock_timeout_ms`', '`2000` ms', 'Wait 1 to 60,000 milliseconds for a session lock. Keep it below the PHP request timeout.'],
            ]],
            'Use separate directories per application and environment. All processes sharing an LMDB directory must agree on map sizes. For several hosts, use a networked session handler.',
        ],
        'check' => [
            'Verify a configuration',
            'Start the first example, then run these checks in a second terminal. The application should answer on port 8080. The private status listener reports when its workers can serve requests.',
            ['Shell',"curl -fsS http://127.0.0.1:8080/\ncurl -fsS http://127.0.0.1:9090/ready\ncurl -fsS http://127.0.0.1:9090/metrics"],
        ],
    ],
    'links' => ['/docs/workers'=>'Create a worker','/docs/amphp'=>'AMPHP (Experimental)','/docs/storage'=>'Cache and session examples','/docs/deployment'=>'Deployment checks',REPO.'/blob/HEAD/docs/configuration.md'=>'Configuration reference'],
];
