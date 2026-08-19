# Changelog

## Unreleased

### Added
- Dev container (Fedora 44, PHP 8.5 NTS with `php-embedded`, Rust 1.97) and cargo workspace scaffold.
- `phrust-proto` crate stub with a stable protocol version constant.
- `phrust-sys`: embeds the PHP engine through a C shim that owns the SAPI struct
  and every version-sensitive call, so PHP API drift is a build error rather
  than undefined behaviour. Two such drifts were caught this way on PHP 8.5:
  `SAPI_OPTION_NO_HEADERS` no longer exists, and `php_execute_script` now
  returns `bool` rather than `zend_result`.
- `phrust-sys`: script execution with output capture and contained PHP fatals.
- `phrust-php`: safe `Interpreter` and `Request` handles, including
  `Request::leak` — the API that keeps a PHP request open across `fork()`.
- `phrust-proto`: frame codec with property-tested round-trips.
- `phrust-zygote`: boots PHP once and forks children that inherit the warm heap.
  Verified: eight requests across forked children observe a single `boot_id`,
  and a 300ms bootstrap is paid exactly once.
- `phrust-master`: HTTP/1 termination with hyper, dispatching to children.
- `phrust`: `serve` and `zygote` subcommands. The walking skeleton runs
  end to end; see [the demo](docs/demo.md).
- Fixed: relative script paths failed to open, because `php_execute_script()`
  chdirs into the script's own directory before opening it, resolving a
  relative path twice. Paths are now canonicalised before reaching PHP.

### Superglobals and the request contract

- `$_SERVER`, `$_GET`, `$_POST`, `$_COOKIE` and `$_FILES` are built per request
  by PHP's own parsers, from request info the child supplies. phrust never
  parses a query string, cookie header or multipart body itself.
- `header()` and `http_response_code()` reach the client.
- `$_SESSION` works, and a **cross-user session leak was fixed**: a reused child
  never runs ext/session's RSHUTDOWN, so PHP reported "a session is already
  active", ignored the incoming cookie and served the *previous* request's
  session. The shim now closes the session and releases `PS(id)` between
  requests, as ext/session does itself.
- `auto_globals_jit` is forced off. With it on, superglobal callbacks fire at
  compile time, so a cached script kept the first request's superglobals for the
  life of the child.
- `SG(server_context)` is set, without which `sapi_activate()` never creates the
  request-body stream and `$_POST` is silently always empty.
- New `RequestEnd::{Reuse, Final}`: a child's last request runs PHP's full
  shutdown, so sessions are written, destructors run and shutdown functions
  fire. Earlier requests cannot, because request shutdown frees the arena the
  booted application lives in.
- Documented in [the warm request mechanism](docs/internals/warm-request-mechanism.md)
  and [superglobals](docs/internals/superglobals.md).
