#!/usr/bin/env bash
# Run from the repository root in a disposable checkout. The adapter tests
# install their own controllers and worker scripts into these applications.
set -euo pipefail

for app in symfony laravel; do
    if [[ -e apps/$app ]]; then
        echo "Refusing to overwrite apps/$app" >&2
        exit 1
    fi
done
mkdir -p apps
export COMPOSER_NO_INTERACTION=1
composer create-project 'symfony/skeleton:7.4.*' apps/symfony --no-dev
(
    cd apps/symfony
    composer require 'symfony/security-bundle:7.4.*' 'symfony/twig-bundle:7.4.*' --update-no-dev
    cp -R ../../docs/fixtures/symfony/. .
    # Composer warmed the new skeleton before our controller existed. Symfony
    # can reuse those routes when the fixture is copied in the same second.
    # This script only runs on an installation it just created.
    if [[ -d var/cache/dev ]]; then
        rm -r var/cache/dev
    fi
    php bin/console cache:warmup
    test -f vendor/autoload_runtime.php
    test -f public/index.php
)

composer create-project 'laravel/laravel:^13' apps/laravel --no-dev
(
    cd apps/laravel
    sed -i -e 's/^SESSION_DRIVER=.*/SESSION_DRIVER=file/' -e 's/^CACHE_STORE=.*/CACHE_STORE=file/' .env
    cp -R ../../docs/fixtures/laravel/. .
    php artisan config:cache
    test -f vendor/autoload.php
)

composer install --working-dir=php/psr7 --no-dev --no-plugins --no-scripts
