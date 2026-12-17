# Summary

# Running phrust

- [Running your PHP application](getting-started.md)
- [Demos](demo.md)
- [Serving an application](serving-applications.md)
- [Running Symfony on phrust](running-symfony.md)
- [Running Laravel on phrust](running-laravel.md)
- [Configuration](configuration.md)
- [Worker mode](worker-mode.md)
  - [Native requests and PSR-7](native-request.md)
  - [AMPHP (Experimental)](amphp.md)
- [Shared cache and sessions](shared-store.md)
- [Warm boot: what it is worth](warm-boot.md)
- [Deploying phrust](deployment.md)
- [Benchmarks](benchmarks.md)
  - [Throughput by mode in RC2](rc2-modes.md)
  - [RC2 worker comparison](rc2-workers.md)
  - [RC2 experiment with concurrent requests](rc2-fibers.md)
  - [RC2 with AMPHP, HTTP and MariaDB](rc2-async.md)
  - [RC2 Symfony and Laravel kernels](rc2-kernels.md)
  - [Running multiple AMPHP workers](rc2-multi.md)
  - [Reproduce the worker comparison](benchmark-method.md)
  - [Benchmark history](benchmark-history.md)
- [Troubleshooting](troubleshooting.md)

# Working on phrust

- [Development](development.md)
- [1.0.1 stability work](1.0.1.md)
- [Testing against real applications](testing-real-applications.md)

# Internals

- [The fork model](internals/fork-model.md)
- [SAPI lifecycle](internals/sapi-lifecycle.md)
- [The warm request mechanism](internals/warm-request-mechanism.md)
- [Superglobals](internals/superglobals.md)
- [Shared store internals](internals/shared-store.md)
- [The master/child protocol](internals/protocol.md)
- [Memory](internals/memory.md)
- [The failure model](internals/failure-model.md)
- [Differential testing](internals/differential-testing.md)

# Design history

- [phrust — design](superpowers/specs/2026-08-19-phrust-design.md)
- [phrust v1 implementation plan](superpowers/plans/2026-08-19-phrust-v1.md)
- [phrust — design v2](superpowers/specs/2026-08-21-phrust-v2.md)
