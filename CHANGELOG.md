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
