<?php
declare(strict_types=1);

use Illuminate\Contracts\Http\Kernel as LaravelKernel;
use Illuminate\Foundation\Application;
use Illuminate\Http\Request as LaravelRequest;
use Illuminate\Support\Facades\Facade;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;

// One warm application per PHP interpreter. Only the explicit prefetch
// phase may suspend. A shared application kernel must never be re-entered.
final class KernelApp
{
    private readonly string $name;
    private readonly Closure $dispatch;
    private bool $busy = false;
    private int $served = 0;

    public function __construct(private readonly Clients $clients, string $framework, bool $requestCycle = false)
    {
        $this->name = match ($framework) {
            'symfony-kernel' => 'symfony',
            'laravel-kernel' => 'laravel',
        };
        $base = getenv('RC2_APP_ROOT');
        if (!$base || !is_dir($base)) {
            throw new RuntimeException('Missing temporary application root');
        }
        require dirname(__DIR__, 3)."/target/rc2-frameworks/{$this->name}/vendor/autoload.php";
        // Workers boot together. The request-cycle fixture primes the same
        // cache with one readiness request before sending parallel traffic.
        $lock = $requestCycle ? null : fopen($base.'/boot.lock', 'c');
        if ($lock !== null && (!$lock || !flock($lock, LOCK_EX))) {
            throw new RuntimeException('Cannot initialize application cache');
        }
        try {
            $this->dispatch = $this->name === 'symfony' ? $this->symfony() : $this->laravel($base);
        } finally {
            if ($lock !== null) {
                fclose($lock);
            }
        }
    }

    private function symfony(): Closure
    {
        require __DIR__.'/SymfonyKernel.php';
        $kernel = new SymfonyKernel('prod', false);
        $kernel->boot();
        $resetter = $kernel->getContainer()->get('services_resetter');
        return static function (Request $request) use ($kernel, $resetter): Response {
            try {
                $response = $kernel->handle($request, catch: false);
                $kernel->terminate($request, $response);
                return $response;
            } finally {
                $resetter->reset();
            }
        };
    }

    private function laravel(string $base): Closure
    {
        $app = Application::configure(basePath: $base)
            ->withRouting(using: static function (): void {
                Illuminate\Support\Facades\Route::match(['GET', 'POST'], '/bench/{kind}',
                    static fn(LaravelRequest $request, string $kind) => self::respond($request, $kind));
            })
            ->withMiddleware(static function (): void {})
            ->withExceptions(static function (): void {})
            ->create();
        $app->instance('request', LaravelRequest::create('http://localhost/'));
        $kernel = $app->make(LaravelKernel::class);
        $kernel->bootstrap();
        return static function (Request $request) use ($app, $kernel): Response {
            $request = LaravelRequest::createFromBase($request);
            try {
                $response = $kernel->handle($request);
                $kernel->terminate($request, $response);
                return $response;
            } finally {
                $app->forgetScopedInstances();
                Facade::clearResolvedInstances();
            }
        };
    }

    public static function respond(Request $request, string $kind): JsonResponse
    {
        $data = ['framework' => $request->attributes->get('framework'), 'route' => $kind];
        if ($kind === 'lookup') {
            $result = $request->attributes->get('lookup');
            if ($request->headers->has('X-Probe')) {
                $data['result'] = $result;
                $data['label'] = $request->headers->get('X-Probe');
                $data['value'] = $request->query->get('value');
                $data['hash'] = hash('sha256', $request->getContent());
            } elseif (($result['message'] ?? null) !== 'Hello, World!') {
                throw new LogicException('Missing lookup result');
            }
        }
        return new JsonResponse($data);
    }

    public function handle(Input $input): array
    {
        if ($input->path === '/state') {
            [$status, $body] = $this->clients->handle($input);
            $state = json_decode($body, true, flags: JSON_THROW_ON_ERROR);
            $state['framework'] = $this->name;
            $state['kernel_calls'] = $this->served;
            $state['slots'] = function_exists('phrust_amphp_concurrency') ? phrust_amphp_concurrency() : 0;
            return [$status, json_encode($state, JSON_THROW_ON_ERROR)];
        }
        if (!in_array($input->path, ['/bench/json', '/bench/lookup'], true)) {
            return $this->clients->handle($input);
        }

        $lookup = null;
        if ($input->path === '/bench/lookup') {
            [$code, $body] = $this->clients->handle(new Input(
                $input->method, '/combined', $input->query, $input->headers, $input->body, $input->peer
            ));
            if ($code !== 200) {
                return [$code, $body];
            }
            $lookup = json_decode($body, true, flags: JSON_THROW_ON_ERROR);
        }

        if ($this->busy) {
            throw new LogicException('Overlapping entry into shared kernel');
        }
        $this->busy = true;
        try {
            $server = ['CONTENT_TYPE' => 'application/octet-stream',
                'HTTP_ACCEPT' => 'application/json', 'REMOTE_ADDR' => $input->peer];
            if (($label = $input->header('X-Probe')) !== '') {
                $server['HTTP_X_PROBE'] = $label;
            }
            $request = Request::create('http://localhost'.$input->path.'?'.$input->query,
                $input->method, server: $server, content: $input->body);
            $request->attributes->set('lookup', $lookup);
            $request->attributes->set('framework', $this->name);
            $response = ($this->dispatch)($request);
            ++$this->served;
            return [$response->getStatusCode(), $response->getContent()];
        } finally {
            $this->busy = false;
        }
    }
}
