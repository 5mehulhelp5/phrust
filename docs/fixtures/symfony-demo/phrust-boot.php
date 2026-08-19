<?php
/**
 * phrust boot script for Symfony.
 *
 * Runs once, in the zygote, before any child is forked. It does everything a
 * request would otherwise repeat: loads the autoloader, builds the service
 * container, compiles the routes — and then stops, without serving anything.
 *
 * It must not open a socket. Doctrine connects lazily, inside the request and
 * therefore inside a child, which is what we want: each child gets its own
 * connection instead of every child sharing one. phrust refuses to start if a
 * socket survives this script.
 */

use App\Kernel;
use Symfony\Component\Dotenv\Dotenv;

require __DIR__ . '/vendor/autoload.php';

if (class_exists(Dotenv::class) && is_readable(__DIR__ . '/.env')) {
    (new Dotenv())->loadEnv(__DIR__ . '/.env');
}

$environment = $_SERVER['APP_ENV'] ?? $_ENV['APP_ENV'] ?? 'prod';
$debug = filter_var($_SERVER['APP_DEBUG'] ?? $_ENV['APP_DEBUG'] ?? false, FILTER_VALIDATE_BOOL);

$kernel = new Kernel($environment, $debug);
$kernel->boot();

$GLOBALS['phrust_kernel'] = $kernel;

/*
 * Keep the environment the boot script loaded.
 *
 * phrust rebuilds $_SERVER and $_ENV for every request, from the process
 * environment plus the CGI variables — which is exactly right for request data,
 * and fatal for anything a boot script put there. Dotenv writes .env into those
 * arrays, so without this snapshot the first request loses every APP_* and
 * DEFAULT_URI value and the container throws EnvNotFoundException.
 */
$GLOBALS['phrust_env'] = $_ENV + array_filter(
    $_SERVER,
    static fn (string $key): bool => str_starts_with($key, 'APP_')
        || str_starts_with($key, 'SYMFONY_')
        || str_starts_with($key, 'DATABASE_')
        || str_starts_with($key, 'MAILER_')
        || str_starts_with($key, 'MESSENGER_')
        || $key === 'DEFAULT_URI',
    ARRAY_FILTER_USE_KEY,
);
