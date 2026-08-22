# Running your PHP application

```bash
cd /path/to/your/app
phrust init .
phrust serve --config phrust.toml
```

That is the whole procedure. `init` works out what kind of application it is,
where the front controller lives, and writes a `phrust.toml` you can read and
edit.

## What init decides

It recognises Symfony, Laravel, WordPress and Magento by the marker files each
framework's own tooling relies on — `artisan`, `bin/magento`, `wp-load.php`,
`bin/console` plus `src/Kernel.php` — and falls back to plain PHP, looking for a
front controller in `public/`, `web/`, `htdocs/` or the root.

Order matters: Magento is checked before Symfony, because a Magento install's
`composer.json` is full of Symfony components and a naive check calls it
Symfony.

**Whatever it finds, the generated configuration starts in `request-cycle`.**
That model rebuilds the application for every request exactly as php-fpm does,
so it asks the application for nothing and the first thing you do with phrust
always works. Getting your application running and making it fast are separate
steps, and this is the first one.

## Making it fast

Worker mode boots the application once and serves many requests from it. It is
the only model that can beat php-fpm rather than match it — and it asks
something in return, because your application's state now outlives the request.

`init` writes the worker script for frameworks phrust has a recipe for, and
comments the two lines that switch it on. It also tells you how much that recipe
is worth trusting:

| | what phrust claims |
|---|---|
| **Symfony** | Proven. `symfony_worker.rs` runs a real Symfony install in worker mode and checks that session isolation and authorization still hold. Measured at about 3× request-cycle. |
| **Laravel** | Proven. `laravel_worker.rs` runs a real Laravel install in worker mode and checks two users' sessions stay separate across interleaved requests. |
| **WordPress** | No recipe, deliberately. Worker mode was built for it and measured: pages come back 200 with the right title and silently missing their stylesheets. Runs perfectly under request-cycle. [Why](worker-mode.md#wordpress-why-there-is-no-recipe). |
| **Magento** | Runs unchanged in request-cycle. Worker mode needs a recipe that resets Magento's container per request; a naive worker serves every URL the first URL's page with 200. One that works exists — see [Magento in worker mode](worker-mode.md#magento-why-there-is-no-recipe) — and phrust runs it at about 7× request-cycle. phrust does not ship it. |

Where the table says proven, a test in this repository runs that framework in
worker mode against a real installation and checks its own defences still hold.
Where it says no recipe, worker mode was tried and the result is recorded rather
than shipped.

The Magento row is the one to read carefully, because "phrust does not ship it"
is not the same as "it cannot be done". Worker mode asks the application to
reset its own state between requests, and for Magento that means feeding
Magento's own `Resetter` every object its container builds. That is application
work, not server work — which is why the answer came from an application rather
than from here.

Framework guides, with measured numbers and troubleshooting:

- [Running Symfony](running-symfony.md)
- [Running Laravel](running-laravel.md)

See [worker mode](worker-mode.md) for what the model asks of your code, and
[configuration](configuration.md) for every option.

## If init gets it wrong

It is a generator, not a runtime dependency: nothing phrust does later consults
it. Edit `phrust.toml`, or write one yourself.

`init` refuses to overwrite an existing `phrust.toml` — pass `--force` when you
mean it — and leaves an existing worker script alone, because both are files you
may have edited.
