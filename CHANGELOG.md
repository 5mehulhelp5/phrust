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
