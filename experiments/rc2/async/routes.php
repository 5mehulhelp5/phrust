<?php
declare(strict_types=1);

use Symfony\Component\Routing\Loader\Configurator\RoutingConfigurator;

return static function (RoutingConfigurator $routes): void {
    $routes->add('bench', '/bench/{kind}')->controller([KernelApp::class, 'respond'])
        ->methods(['GET', 'POST'])->stateless();
};
