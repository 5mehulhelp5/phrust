# Serving an application

phrust runs in one of two modes. Both are configured on the command line.

## Single handler

```bash
phrust serve --handler /srv/app/index.php
```

Every request runs that one script. Simple, and right for a service with a
single entry point — but a client can never reach any other file, so static
assets and secondary entry points are invisible.

## Document root

```bash
phrust serve --docroot /srv/app/public --index index.php
```

Now each request path is resolved against the document root, the way nginx and
php-fpm together would:

| Request | Resolves to |
|---|---|
| `/` | `index.php` — the front controller |
| `/wp-admin/index.php` | that script, `SCRIPT_NAME=/wp-admin/index.php` |
| `/assets/app.css` | the file, served by the master; PHP is never involved |
| `/blog/hello-world` | `index.php` with `PATH_INFO=/blog/hello-world` |
| `/sub/` | `sub/index.php`, if present |

That last row is what makes framework routing work: anything not on disk falls
through to the front controller, which is exactly what a `try_files
$uri /index.php$is_args$args` block does.

`--index` sets the front controller; it defaults to `index.php`.

## The security rules

Resolution is the security boundary, so the rules are explicit and each one has
a test that fails if the defence is removed.

**Nothing may leave the document root.** Traversal is refused on the decoded,
component-split path, so `../`, `%2e%2e%2f` and `..%2f` are all caught — string
matching on `"../"` misses two of those three. A NUL byte in the path is
refused outright, since it truncates the path for the OS but not for the check.

**Symlinks are followed, then checked.** Every component of `/escape.txt` looks
ordinary; only asking the filesystem where it really lands reveals that it
points outside. A path that exists but resolves outside the root is refused
rather than handed to the front controller, so it behaves exactly like `../`.

**Dotfiles are invisible.** `.env`, `.git`, `.htaccess` — everything modern PHP
applications keep next to their code. A request for one is a 404, not a 403,
because a 403 confirms the file exists.

**Unknown file types are never guessed as HTML.** Content types come from a
short allow-list; anything else is `application/octet-stream`. Guessing
`text/html` on user-uploaded content is an XSS vector.

**The child re-checks.** The master decides which script to run, and the child
verifies the path is inside the document root before executing it. That check
is nearly free and the consequence of getting it wrong is arbitrary code
execution, so it is done twice.

### Verifying it yourself

```bash
docker compose run --rm dev cargo test -p phrust-master --lib -- --test-threads=1
docker compose run --rm dev cargo test -p phrust --test docroot -- --test-threads=1
```

The unit tests cover resolution; the integration tests fire the same attacks at
a running server with `curl --path-as-is`, which is required — without it curl
normalises `../` away and the attack never reaches the server at all.
