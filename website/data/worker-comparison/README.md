# One PHP handler on two servers

The two `index.php` files implement the same session counter. The only
difference is the name of the function that waits for the next request.

| Worker configuration | How a request reaches PHP |
|---|---|
| Phrust process worker | The Rust HTTP server forwards it over a Unix socket to a child process. The supervisor can replace one child independently. |
| Phrust with `--in-process` | A PHP thread in the Rust server takes the request from a shared queue. |
| FrankenPHP worker | Go dispatches the request to a PHP thread inside the Caddy process. |

The same Phrust file works with both configurations. A native crash in a
thread can bring down the whole server in either threaded setup.

## What stays in memory

1. At boot, each worker generates `$boot` and creates the `$visit` callback once.
2. The loop waits for a request. The runtime prepares the request globals and invokes `$visit`.
3. The callback opens the visitor's session, increments its counter, and prints the worker boot ID and the count.
4. On normal completion, the runtime finishes the open PHP session and clears the request's session state. The saved counter remains available through the visitor's cookie.
5. The same worker can handle another visitor. The loop exits when the server asks it to stop.

The boot ID deliberately persists. Keep user-specific data out of persistent
variables and reset any stateful application services between requests.
A successful session test covers the counter here. Test your own services separately.

## Run the test

Install `phrust` with thread-safe PHP, `frankenphp`, Bash and curl. Provide
a writable PHP file session directory and an available loopback port 18181.
From the unpacked example directory run the following command.

```sh
bash test.sh
```

The script runs the three configurations one at a time, with one worker each.
It requests the page as A, then B, then A with the original cookie.
Within each run, the same boot ID should appear three times.

| Request | Example response |
|---|---|
| A, first visit | `68d139cd 1` |
| B, separate browser | `68d139cd 1` |
| A, returning | `68d139cd 2` |

Tested locally with Phrust 1.0.0-rc1 on PHP 8.5.13 ZTS and FrankenPHP
1.12.7 on PHP 8.5.9 ZTS. This checks behavior. The performance comparison
uses a separate set of runs with PHP 8.5.9 on both servers.

## Start a single configuration

Run one command at a time from the unpacked example directory. Stop the
server with Ctrl+C before starting another. Open
`http://127.0.0.1:18181/index.php` in your browser.

**Phrust process worker**

```sh
(cd phrust && phrust serve --listen 127.0.0.1:18181 --docroot . --mode worker --worker index.php --children 1)
```

**Phrust in-process worker**

```sh
(cd phrust && phrust serve --listen 127.0.0.1:18181 --docroot . --mode worker --worker index.php --children 1 --in-process)
```

**FrankenPHP worker**

```sh
(cd frankenphp && frankenphp php-server --listen 127.0.0.1:18181 --root . --worker "$PWD/index.php,1")
```

## Further reading

- [Phrust worker mode](https://github.com/jakwinkler/phrust/blob/main/docs/worker-mode.md)
- [FrankenPHP worker mode](https://frankenphp.dev/docs/worker/)
- [FrankenPHP thread architecture](https://frankenphp.dev/docs/internals/)
- [The Symfony worker used by both servers](https://github.com/jakwinkler/phrust/blob/main/docs/fixtures/symfony/public/phrust-worker.php)
