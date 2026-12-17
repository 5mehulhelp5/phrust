<?php
// The same content renders as HTML, individual Markdown files and llms-full.txt.
return [
    '/docs' => [
        'title' => 'Quick start',
        'lead' => 'These guides cover Phrust '.VERSION.'. The Linux x86-64 installer ships '.INSTALL_VERSION.' with PHP 8.5.13 ZTS. Experimental AMPHP requires a build with the optional feature.',
        'sections' => [
            'install' => [
                'Install Phrust',
                'Use a Linux x86-64 system with glibc 2.35 or later, libgcc, curl, tar, gzip and sha256sum. The installer verifies the archive against its built-in SHA-256 digest and checks the binary version before installing. It leaves shell profiles and system packages alone.',
                ['Shell', INSTALL],
                'The default directory is `$HOME/.local/bin`, or `/usr/local/bin` when running as root. If your shell cannot find Phrust, add the directory to your PATH. Run the following as a regular user.',
                ['Shell', 'export PATH="$HOME/.local/bin:$PATH"'."\n".'phrust --version'],
                'To inspect the script before running it or choose a destination, download it first. Set `PHRUST_REPLACE=1` only when intentionally replacing an existing binary. Remove the installed executable to uninstall.',
                ['Shell', 'curl -fsSL https://phrust.dev/install.sh -o install.sh'."\n".'less install.sh'."\n".'BIN_DIR="$HOME/.local/bin" sh install.sh'],
                'To update a previously installed binary in the default directory, use the same user who installed it, then restart running workers.',
                ['Shell', 'curl -fsSL https://phrust.dev/install.sh | PHRUST_REPLACE=1 sh'],
                'The release includes OPcache, mbstring, OpenSSL, SQLite and MySQL support. Check your application’s required extensions. The binary uses its own PHP build and does not inherit your CLI extensions.',
            ],
            'hello' => [
                'Serve your first page',
                'From an empty directory, create a front controller and listen on loopback.',
                ['Shell', <<<'SH'
mkdir public
echo '<?php echo "Hello from PHP ", PHP_VERSION, PHP_EOL;' > public/index.php
phrust serve --docroot public --listen 127.0.0.1:8080
SH],
                'In a second terminal run `curl -fsS http://127.0.0.1:8080/`. Expect `Hello from PHP 8.5.13`. Stop the server with Ctrl+C.',
            ],
            'docker' => [
                'Try the demo with Docker',
                'This optional source build requires Git, Docker and a POSIX shell. The first run compiles Rust and the PHP integration.',
                ['Shell', "git clone ".REPO.".git\ncd phrust\n".DOCKER_BUILD."\n".DOCKER_RUN],
                'Keep the server running. In another terminal, request the included example.',
                ['Shell', 'curl -fsS http://127.0.0.1:8080/'],
                'Expect `hello from php` followed by the PHP version. Stop the demo with Ctrl+C. The compiled server stays in `target/release/phrust` in your checkout.',
            ],
            'cli' => [
                'Run your project',
                'If `phrust` is already on your PATH, run these commands from the application root. The installer bundles PHP. A dynamically linked source build needs its matching PHP library, so use a Docker build inside the same image.',
                ['Shell', CLI_START],
                'Open `http://127.0.0.1:8080/`. Phrust detects the framework, chooses a public document root and writes `phrust.toml` in request-cycle mode. Review that file before deployment. If one already exists, skip `init` and run the second command.',
            ],
            'mount' => [
                'Serve an app from Docker',
                'After building the demo above, run these commands from the Phrust repository. Set the application path to a project with an installed dependency tree and `public/index.php`.',
                ['Shell', <<<'SH'
APP=/absolute/path/to/your/project
docker run --rm --init -p 127.0.0.1:8080:8080 \
  -u "$(id -u):$(id -g)" -v "$PWD:/work" -v "$APP:/app" \
  phrust-dev target/release/phrust serve \
  --docroot /app/public --listen 0.0.0.0:8080
SH],
                'For a project with a different front controller, adjust `--docroot`. Keep private files outside the public directory.',
            ],
            'next' => [
                'Choose a lifecycle',
                'Start with the default. Check a dynamic route and a static file before switching to workers. The server handles HTTP/1.1. Terminate HTTPS at a reverse proxy when exposing an application publicly.',
            ],
        ],
        'links' => ['/install.sh'=>'Inspect the installer','/docs/amphp'=>'Build the experimental RC2 AMPHP worker','/docs/configuration'=>'Configure phrust.toml','/docs/modes'=>'Compare execution modes', '/docs/frameworks'=>'Framework setup', REPO.'/blob/HEAD/docs/development.md'=>'Build reference'],
    ],
    '/docs/modes' => [
        'title' => 'Execution modes',
        'lead' => 'The HTTP layer runs in Rust. PHP executes your application. Choose how much application state should survive the end of each request.',
        'sections' => [
            'request-cycle' => [
                'Request cycle',
                'Phrust starts PHP once in a parent process and runs PHP request startup and shutdown in its children. The front controller runs on every request. Choose this default for WordPress, Magento or a new integration.',
                ['Shell','phrust serve --docroot public --mode request-cycle'],
                'Leave the default request count in place for entry points that assume a fresh process. For example, a front controller using `require_once` can return an empty response if reused.',
            ],
            'worker' => [
                'Workers',
                'Each worker boots its application once and accepts many requests. Phrust refreshes HTTP request data. Your worker must reset framework and application state such as the active user and tenant.',
                ['Shell','phrust serve --mode worker --docroot public --worker worker.php --children 4'],
                'Separate PHP processes are the default. With a ZTS build, `--in-process` runs the HTTP server and PHP threads in one process. It removes the socket handoff between Rust and PHP. A native extension crash can take down the whole server.',
            ],
            'fork' => [
                'Fork per request',
                'Run a bootstrap script once, then fork a child from that warmed state for each request. The child exits when done. Open database connections and other sockets in the child so each request owns its connections.',
                ['Shell', 'phrust serve --mode fork-per-request --boot fixtures/cycle/boot.php --handler fixtures/cycle/check.php'],
                'Run this example at the repository root. The fixture should return `BOOTED CLASS_PRESENT OBJECT_alive`. Measure your own bootstrap time against the cost of forking before choosing this mode.',
            ],
        ],
        'links' => ['/docs/workers'=>'Create a worker','/compare'=>'Phrust vs FrankenPHP',REPO.'/blob/HEAD/docs/warm-boot.md'=>'Warm boot measurements'],
    ],
    '/docs/frameworks' => [
        'title' => 'Frameworks',
        'lead' => 'Phrust recognizes Symfony, Laravel, WordPress and Magento. Start with a working application and its dependencies installed.',
        'sections' => [
            'detect' => [
                'Generate a configuration',
                'From the application root, run the following commands. Use an existing `phrust.toml` if you already have one.',
                ['Shell', CLI_START],
                'Check the generated document root and serve a real page in request-cycle mode. For Symfony and Laravel, `init` also writes a worker script if one does not already exist.',
            ],
            'symfony' => [
                'Symfony',
                'The generated worker boots the kernel once. It handles and terminates each request and resets the kernel for the next one. Register stateful services for reset and check that authentication and authorization agree with the request-cycle baseline.',
                ['Shell','APP_ENV=prod APP_DEBUG=0 phrust serve --config phrust.toml'],
            ],
            'laravel' => [
                'Laravel',
                'The worker reuses the booted application. Review singletons that hold user data. Alternate two test users and compare the response bodies and cookies with the default configuration.',
                ['Shell','APP_ENV=production APP_DEBUG=false phrust serve --config phrust.toml'],
            ],
            'enable' => [
                'Enable the worker recipe',
                'In the generated `[php]` section, enable the `worker` path. Set `mode` under `[pool]` to `"worker"`. Keep the framework-specific settings in the rest of the file. The result should include these settings with your own paths.',
                ['TOML',<<<'TOML'
[php]
docroot = "/srv/app/public"
worker = "/srv/app/public/phrust-worker.php"

[pool]
mode = "worker"
children = 4
TOML],
                'Restart the server. Repeat a dynamic request and verify that the same worker boot ID can serve multiple requests before increasing concurrency.',
            ],
            'wordpress' => [
                'WordPress and Magento',
                'Use request-cycle mode. WordPress can lose styles when script globals survive a request. Magento can retain the previous route. Phrust ships no resident worker recipe for either application.',
                'For WordPress compare the homepage with a single post, including style tags. For Magento compare the storefront, login page and a missing URL. Confirm distinct page titles and a real 404.',
            ],
        ],
        'links' => [REPO.'/blob/HEAD/docs/running-symfony.md'=>'Symfony reference',REPO.'/blob/HEAD/docs/running-laravel.md'=>'Laravel reference','/testing'=>'Test your app'],
    ],
    '/docs/workers' => [
        'title' => 'Worker mode',
        'lead' => 'Move expensive application startup outside the request handler. Keep request-specific data inside it.',
        'sections' => [
            'script' => [
                'Write a worker',
                'Create `worker.php` beside your `public` directory. Keep an existing `public/index.php` for the front controller. This example creates a boot ID and counts the requests handled by one worker.',
                ['PHP',<<<'PHP'
<?php
$boot = bin2hex(random_bytes(6));
$count = 0;

while (phrust_handle_request(
    static function () use ($boot, &$count): void {
        header('Content-Type: application/json');
        echo json_encode(['boot' => $boot, 'request' => ++$count]);
    }
)) {}
PHP],
            ],
            'verify' => [
                'Verify reuse',
                'Start with one worker so every request goes to the same application instance.',
                ['Shell','phrust serve --docroot public --mode worker --worker worker.php --children 1'],
                'Run the following command twice in another shell. The boot ID should remain stable and the counter should increment.',
                ['Shell','curl -fsS http://127.0.0.1:8080/'],
                'The counter is intentionally shared between requests. Never use a shared variable like this to store the current user. Release request-scoped services in a `finally` block when cleanup must run even after exceptions.',
            ],
            'threads' => [
                'Use in-process workers',
                'Build with Zend Thread Safety (ZTS). Run these commands from the Phrust source root. The example uses the tiny worker included in the repository.',
                ['Shell', DOCKER_BUILD."\n".ZTS_BUILD."\n".<<<'SH'
docker run --rm --init -p 127.0.0.1:8080:8080 \
  -u "$(id -u):$(id -g)" -v "$PWD:/work" phrust-dev-zts \
  cargo run --locked --release -p phrust -- serve \
  --listen 0.0.0.0:8080 --docroot fixtures/bench-hello \
  --mode worker --worker fixtures/bench-hello/worker.php \
  --children 4 --in-process
SH],
                'Every PHP extension must support thread-safe execution. Workers share process resources and receive requests from a shared queue. Leave off `--in-process` for separate worker processes.',
            ],
            'amphp' => [
                'AMPHP (Experimental)',
                'An RC2 worker can overlap asynchronous waits. The AMPHP scheduler passes a separate input to each handler. Keep request data local. A shared application kernel must finish dispatch and cleanup before another request enters it. The regular loop above processes one request at a time.',
            ],
            'recycle' => [
                'Recycle deliberately',
                'Set `pool.requests_per_child` to a positive request count or `pool.recycle_memory_mib` to a positive live PHP heap threshold. At a threshold, Phrust sends the response and restarts the application. This threshold excludes some native memory, so monitor process memory too.',
            ],
        ],
        'links' => ['/docs/amphp'=>'AMPHP example and cleanup rules','/docs/configuration'=>'Configure your pool','/docs/storage'=>'Share cache and sessions','/compare#test'=>'Test session isolation',REPO.'/blob/HEAD/docs/worker-mode.md'=>'Worker internals'],
    ],
    '/docs/amphp' => require ROOT.'/data/amphp.php',
    '/docs/configuration' => require ROOT.'/data/configuration.php',
    '/docs/storage' => [
        'title' => 'Cache and sessions',
        'lead' => 'Share values between PHP workers on one host. The optional store keeps cache and session budgets separate.',
        'sections' => [
            'memory' => [
                'In-memory store',
                'For an in-process worker pool, add this table to `phrust.toml`. Data survives worker recycling and disappears when the server exits.',
                ['TOML',<<<'TOML'
[store]
backend = "memory"
cache_mib = 64
session_mib = 64
cache_eviction = "earliest-expiry"
TOML],
                'The default policy rejects writes when full. Earliest-expiry eviction can reclaim expiring cache keys. Live sessions and permanent cache keys are exempt.',
            ],
            'lmdb' => [
                'Persistent storage with LMDB',
                'For separate processes, use LMDB on a local disk. Give the service user write access to an absolute directory outside the web root. Use the same path for pools that should share data.',
                ['TOML',<<<'TOML'
[store]
backend = "lmdb"
path = "/var/lib/phrust/shop"
cache_mib = 128
session_mib = 128
lock_timeout_ms = 2000
TOML],
                'Concurrent writes in one process can share a synchronous commit. Allow space for index pages and transactions. For several machines, use a networked service.',
            ],
            'php' => [
                'Read and write in PHP',
                'A TTL is measured in seconds. Check whether a write succeeded. The counter operation is atomic.',
                ['PHP',<<<'PHP'
<?php
if (phrust_cache_set('greeting', 'hello', 60)) {
    echo phrust_cache_get('greeting');
}
$visits = phrust_cache_increment('visits', 1, 60);
PHP],
            ],
            'sessions' => [
                'Enable native PHP sessions',
                'With a configured store, merge these keys into `[php.directives]` and restart. PHP will use the store for `session_start()`. Close the session early with `session_write_close()` to release its per-ID lock before slow work.',
                ['TOML',<<<'TOML'
[php.directives]
"session.save_handler" = "phrust"
"session.use_strict_mode" = true
"session.gc_maxlifetime" = 3600
TOML],
            ],
        ],
        'links' => [REPO.'/blob/HEAD/docs/shared-store.md'=>'Storage and framework adapters','/testing#soak'=>'Run a memory soak'],
    ],
    '/docs/deployment' => [
        'title' => 'Deployment',
        'lead' => 'Run Phrust on Linux behind a reverse proxy. Start with a canary, compare it with your existing service and keep a rollback available.',
        'sections' => [
            'proxy' => [
                'Put a reverse proxy in front',
                'Phrust serves HTTP/1.1. Use a proxy for certificates, HTTPS and HTTP/2 or HTTP/3. Bind the app privately and forward the original host and scheme. This nginx location belongs inside a configured server block.',
                ['nginx',<<<'NGINX'
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
}
NGINX],
            ],
            'status' => [
                'Check readiness and capacity',
                'Set `server.status_listen` to `127.0.0.1:9090`. The status listener is separate from application routing. Check readiness before shifting traffic.',
                ['Shell', "curl -fsS http://127.0.0.1:9090/health\ncurl -fsS http://127.0.0.1:9090/ready\ncurl -fsS http://127.0.0.1:9090/metrics"],
                'Health reports whether the master responds. Readiness requires a live worker within deadline in each pool. Monitor `phrust_pool_queued`, `phrust_pool_overdue`, `phrust_dispatch_seconds` and `phrust_zygote_restarts_total`.',
            ],
            'timeouts' => [
                'Plan for timeouts',
                'With in-process workers, an HTTP deadline returns 504 and requests a Zend interrupt. Native calls may block past the deadline. If every live thread is overdue, readiness fails. After 30 seconds in that state the process exits. Use a service manager that restarts failed processes.',
                'Process workers use a separate watchdog that can kill a blocked child. A request may have already produced side effects. Avoid automatically retrying writes.',
            ],
            'rollback' => [
                'Drain and roll back',
                'Keep the previous binary and its matching configuration. On regression, route traffic back to the previous healthy deployment. Send SIGTERM to drain the candidate. Give the supervisor more time than `server.shutdown_grace`. Test schema compatibility and session continuity before a real cutover.',
            ],
        ],
        'links' => [REPO.'/blob/HEAD/docs/deployment.md'=>'Deployment reference','/testing'=>'Release checks'],
    ],
    '/testing' => [
        'title' => 'Testing Phrust',
        'lead' => 'Start with a real HTTP response. Then check request isolation, worker recovery and memory over time. Run repository tests in a disposable checkout.',
        'sections' => [
            'smoke' => [
                'Smoke test a running app',
                'With the CLI installed, start a project that has a public directory. The status port stays separate from your application.',
                ['Shell','phrust serve --docroot public --listen 127.0.0.1:8080 --status-listen 127.0.0.1:9090'],
                'From a second terminal, check the page body and confirm that the pool is ready. Test different URLs and expected content, including a missing page. A successful status alone can hide a wrong response.',
                ['Shell',"curl -i http://127.0.0.1:8080/\ncurl -fsS http://127.0.0.1:9090/ready"],
            ],
            'suite' => [
                'Run the Rust and HTTP suites',
                'Run from a fresh repository root. The fixture installer creates Symfony and Laravel apps under `apps/`. It refuses to overwrite an existing installation. Run the sensitive memory test separately to limit noise.',
                ['Shell',DOCKER_BUILD."\n".<<<'SH'
docker run --rm --init -u "$(id -u):$(id -g)" -v "$PWD:/work" \
  -e HOME=/tmp/user phrust-dev bash -ec '
  mkdir -p "$HOME"
  bash tests/setup-apps.sh
  cargo test --locked --workspace -- --test-threads=1 --skip fork_per_request_zygote_memory_is_stable
  cargo test --locked -p phrust --test memory -- --test-threads=1 fork_per_request_zygote_memory_is_stable
  cargo build --locked --release -p phrust
  python3 tests/production.py target/release/phrust
  python3 tests/php_ini.py target/release/phrust
'
SH],
                'The Magento cases need a separately installed storefront, MariaDB and OpenSearch. The WordPress smoke test expects a stock installation on port 8085. See the application test guide below.',
            ],
            'workers' => [
                'Check workers and isolation',
                'Use the same checkout and fixtures. These tests cover worker reuse, timeouts, an interrupted request, concurrent sessions, cache pressure and framework adapters.',
                ['Shell',ZTS_BUILD."\n".<<<'SH'
docker run --rm --init -u "$(id -u):$(id -g)" -v "$PWD:/work" \
  -e HOME=/tmp/user phrust-dev-zts bash -ec '
  mkdir -p "$HOME"
  cargo build --locked --release -p phrust
  python3 tests/in_process.py
  python3 tests/php_ini.py target/zts/release/phrust --in-process
  python3 tests/store.py
  python3 tests/store_adapters.py
'
SH],
            ],
            'soak' => [
                'Measure memory under load',
                'The mixed workload starts its own server. Eight clients maintain independent sessions while the cache evicts expiring entries. Start with 180 seconds. Workers recycle every 5,000 requests by default.',
                ['Shell',<<<'SH'
docker run --rm --init -u "$(id -u):$(id -g)" -v "$PWD:/work" \
  phrust-dev-zts python3 tests/store_soak.py target/zts/release/phrust 180
SH],
                'For the eight-hour test, replace `180` with `28800`. Run the same command in another terminal with `--requests-per-child 0` appended to keep all four workers alive. Save each run’s standard output to a separate file.',
                'Inspect the JSON lines for process memory, file descriptors, requests and evictions. Check for `"passed": true` in the last line after shutdown. Repeat with your application and extensions before deploying.',
            ],
            'benchmark' => [
                'Measure your own endpoint',
                'With `oha` on the client and a local test server, first verify that the route returns the expected body. Warm it up, keep concurrency fixed and measure five rounds. Replace the URL with a read-only test route in your development environment.',
                ['Shell',<<<'SH'
URL=http://127.0.0.1:8080/
export NO_COLOR=true
curl -fsS "$URL"
oha --no-tui -c 64 -z 3s "$URL"
for run in 1 2 3 4 5; do
  oha --no-tui --http-version 1.1 --disable-compression -r 0 \
    -c 64 -z 10s -w --output-format json "$URL" > "run-$run.json"
done
SH],
                'This Python snippet reads the five JSON files and rejects client errors or non-200 responses. Check the printed response sizes for unexpected changes.',
                ['Python',<<<'PYTHON'
import json
from pathlib import Path
from statistics import median

runs = [json.loads(Path(f'run-{i}.json').read_text()) for i in range(1, 6)]
for run in runs:
    assert not run['errorDistribution']
    assert set(run['statusCodeDistribution']) == {'200'}
    count = run['statusCodeDistribution']['200']
    print('Bytes per response', run['summary']['totalData'] / count)
print('Median req/s', median(r['summary']['requestsPerSec'] for r in runs))
print('Median p95 ms', median(r['latencyPercentiles']['p95'] for r in runs) * 1000)
PYTHON],
                'For comparisons, keep the same PHP version, runtime settings and worker count. Rotate the server order after each round. The sample above measures one local endpoint. The published worker comparison also checked response content and worker identities.',
            ],
        ],
        'links' => ['/benchmarks/modes'=>'RC2 throughput by mode','/benchmarks/emcube'=>'24-hour emCube soak and guest cart checks','/benchmarks/soak'=>'Eight-hour soak results','/benchmarks'=>'Benchmark results',REPO.'/blob/HEAD/docs/testing-real-applications.md'=>'Application test guide',REPO.'/tree/HEAD/tests'=>'Test sources'],
    ],
    '/benchmarks/modes' => require ROOT.'/data/modes.php',
    '/benchmarks/soak' => require ROOT.'/data/soak.php',
    '/benchmarks/emcube' => require ROOT.'/data/emcube.php',
    '/compare' => require ROOT.'/data/compare.php',
    '/activity' => activityGuide(),
    '/about' => require ROOT.'/data/about.php',
    '/agents' => [
        'title' => 'Phrust for AI agents',
        'lead' => 'Give your coding assistant the same guides and measurements you see here. Every guide has a Markdown URL and all benchmark samples are available as structured data.',
        'sections' => [
            'context' => [
                'Load the right context',
                'Use `/llms.txt` to discover topics. Retrieve a single guide by appending `.md` to its URL, or load the complete collection from `/llms-full.txt`. You can also request a guide or benchmark report with the header `Accept: text/markdown`. All of these work without JavaScript.',
                ['Shell',"curl -fsS ".ORIGIN."/llms.txt\ncurl -fsS ".ORIGIN."/docs/workers.md"],
            ],
            'agent-search' => [
                'Search the documentation',
                'Send a GET request to `/.well-known/search?q={query}` with short, URL-encoded keywords. Each result links to a guide or benchmark report in Markdown. Use `/search.json` for JSON results. Both endpoints accept a single UTF-8 query of up to 256 bytes. All search terms must match.',
                ['Shell',"curl -fsSG --data-urlencode 'q=Laravel session' ".ORIGIN."/.well-known/search"],
                'The homepage and every guide support `Accept: text/markdown`. Responses include search metadata and an approximate token count based on four bytes per token. Direct Markdown URLs work without a custom header.',
            ],
            'mcp' => [
                'Connect an MCP client',
                'Add `https://phrust.dev/mcp` as a Streamable HTTP server. The public tools require no account or API key. Use `search_phrust` with a `query` to find documents and `read_phrust` with a `path` such as `/docs/workers` to read one. These tools only read published content. Keep credentials and private project data out of search queries.',
                'Browsers with WebMCP support can also run `search_phrust` directly from this page. The downloadable setup skill includes steps for checking a PHP project and testing session isolation. Verify its SHA-256 digest against the skill index before using it.',
            ],
            'prompt' => [
                'Set up an existing PHP application',
                ['Prompt','Read '.ORIGIN.<<<'TEXT'
/llms.txt and the relevant Phrust guides.
Inspect this project's framework, document root and current PHP runtime.
Keep existing configuration intact. Start in request-cycle mode on loopback.
Verify a dynamic page and a static file. Report the commands, expected
output and any differences. Check request isolation before proposing workers.
TEXT],
            ],
            'compare' => [
                'Analyze the measurements',
                ['Prompt','Read '.ORIGIN.<<<'TEXT'
/benchmarks.json. Group runs by framework and server.
Calculate median throughput, p95 latency, PSS, CPU time and cycles per
request from all five rounds. Check cycles divided by requests per run.
Check the published medians, show the range, and explain which settings
were shared and which differed. Keep the conclusions specific to each route.
TEXT],
                'Each entry in `routes` has a path and a `servers` object. A server contains `runs` and `median`. Throughput is in requests per second and latency fields use milliseconds.',
                'For each run, `pss_mib` is the server’s proportional memory in MiB immediately after the run. The server used `cpu_us` microseconds of CPU time per response. Divide total hardware `cycles` by successful `requests` to check `cycles_per_request`. Compute the median of those ratios across rounds. Keep the two frameworks separate.',
            ],
        ],
        'links' => ['/llms.txt'=>'Guide index','/llms-full.txt'=>'Full text','/benchmarks.json'=>'Benchmark JSON','/benchmarks.csv'=>'Benchmark CSV','/benchmarks/soak.md'=>'Eight-hour soak report','/benchmarks/soak.csv'=>'Soak samples'],
    ],
];
