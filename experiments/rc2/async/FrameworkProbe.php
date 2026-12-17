<?php
declare(strict_types=1);

use Illuminate\Container\Container;
use Illuminate\Events\Dispatcher;
use Illuminate\Http\Request as LaravelRequest;
use Illuminate\Routing\CallableDispatcher;
use Illuminate\Routing\Contracts\CallableDispatcher as CallableContract;
use Illuminate\Routing\Router;
use Symfony\Component\EventDispatcher\EventDispatcher;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\RequestStack;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\HttpKernel\Controller\ControllerResolver;
use Symfony\Component\HttpKernel\HttpKernel;
use Symfony\Component\Routing\Matcher\UrlMatcher;
use Symfony\Component\Routing\RequestContext;
use Symfony\Component\Routing\Route;
use Symfony\Component\Routing\RouteCollection;

// Narrow component-level probes. No application bootstrap, facades, shared
// request stack, session middleware, HTTP globals or response emission.
final readonly class FrameworkProbe
{
    public function __construct(private Clients $app, private string $framework)
    {
        if (!in_array($framework, ['laravel', 'symfony'], true)) {
            throw new InvalidArgumentException('Unsupported fixture');
        }
        require dirname(__DIR__, 3)."/target/rc2-frameworks/$framework/vendor/autoload.php";
    }

    public function handle(Input $input): array
    {
        if (!str_starts_with($input->path, '/orders/')) {
            return $this->app->handle($input);
        }

        $request = Request::create(
            'http://localhost'.$input->path.'?'.$input->query, $input->method,
            server: ['HTTP_X_PROBE' => $input->header('X-Probe'), 'REMOTE_ADDR' => $input->peer,
                'CONTENT_TYPE' => 'application/octet-stream'],
            content: $input->body,
        );
        $response = $this->framework === 'symfony'
            ? $this->symfony($request)
            : $this->laravel(LaravelRequest::createFromBase($request));
        return [$response->getStatusCode(), $response->getContent()];
    }

    private function lookup(Request $request): array
    {
        [$code, $body] = $this->app->handle(new Input(
            $request->getMethod(), '/combined', $request->server->get('QUERY_STRING'),
            [['X-Probe', $request->headers->get('X-Probe', '')]],
            $request->getContent(), $request->getClientIp(),
        ));
        if ($code !== 200) {
            throw new RuntimeException('Fixture lookup failed');
        }
        // Observe the framework request again after the two suspension points.
        return [
            'result' => json_decode($body, true, flags: JSON_THROW_ON_ERROR),
            'header' => $request->headers->get('X-Probe'),
            'query' => $request->query->get('value'),
            'hash' => hash('sha256', $request->getContent()),
        ];
    }

    private function symfony(Request $request): Response
    {
        $stack = new RequestStack();
        $controller = function (Request $request, string $id) use ($stack): JsonResponse {
            $data = $this->lookup($request);
            if ($stack->getCurrentRequest() !== $request || $request->attributes->get('id') !== $id) {
                throw new LogicException('Symfony request changed while suspended');
            }
            return new JsonResponse(['id' => $id] + $data);
        };
        $routes = new RouteCollection();
        $routes->add('order', new Route('/orders/{id}', ['_controller' => $controller], methods: ['POST']));
        $matcher = new UrlMatcher($routes, (new RequestContext())->fromRequest($request));
        $request->attributes->add($matcher->match($request->getPathInfo()));
        $kernel = new HttpKernel(new EventDispatcher(), new ControllerResolver(), $stack);
        $response = $kernel->handle($request, catch: false);
        $kernel->terminate($request, $response);
        if ($stack->getCurrentRequest() !== null) {
            throw new LogicException('Unbalanced Symfony request stack');
        }
        return $response;
    }

    private function laravel(LaravelRequest $request): Response
    {
        $scope = new Container();
        $scope->instance(LaravelRequest::class, $request);
        $scope->instance(CallableContract::class, new CallableDispatcher($scope));
        $router = new Router(new Dispatcher($scope), $scope);
        $router->post('/orders/{id}', function (LaravelRequest $request, string $id) use ($router) {
            $data = $this->lookup($request);
            if ($router->getCurrentRequest() !== $request || $request->route('id') !== $id) {
                throw new LogicException('Laravel route changed while suspended');
            }
            return new Illuminate\Http\JsonResponse(['id' => $id] + $data);
        });
        try {
            return $router->dispatch($request);
        } finally {
            $scope->flush();
        }
    }
}
