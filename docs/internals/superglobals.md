# Superglobals

Where PHP's request variables come from, and who is responsible for each.

## The division of labour

```
master (Rust)          child (Rust)                 PHP
────────────           ────────────                 ───
parses HTTP    ──────► builds $_SERVER entries ───► register_server_variables()
                       sets SG(request_info)  ───► $_GET   from query_string
                       hands over the body    ───► $_POST  via read_post
                       hands over Cookie      ───► $_COOKIE via read_cookies
                                              ───► $_FILES via rfc1867
```

phrust never parses a query string, a cookie header, or a multipart body
itself. Doing so would guarantee subtle divergence from php-fpm on the
edge cases — repeated keys, array syntax like `a[b][]`, encoding quirks. PHP's
own parsers are handed the raw material and produce the arrays.

`crates/phrust-php/src/serve.rs` is the only place that knows CGI conventions.

## `$_SERVER`

Built from three sources:

1. **PHP itself** adds `REQUEST_TIME`, `REQUEST_TIME_FLOAT` and the environment.
2. **phrust** adds the CGI variables: `REQUEST_METHOD`, `REQUEST_URI`,
   `QUERY_STRING`, `SCRIPT_NAME`, `SCRIPT_FILENAME`, `PHP_SELF`,
   `DOCUMENT_ROOT`, `SERVER_PROTOCOL`, `SERVER_SOFTWARE`, `SERVER_NAME`,
   `SERVER_PORT`, `REMOTE_ADDR`, `GATEWAY_INTERFACE`.
3. **Request headers**, mapped by the CGI rule below.

Rust packs the names and values into a reusable buffer on the owning
thread. Each entry describes its position in that buffer. The SAPI gets
the whole batch after the buffer has finished growing. It imports the
environment on every request, reserves space for the entries and registers
ordinary CGI keys with PHP's `php_register_known_variable()`. Names that
need normalization or array parsing go through `php_register_variable_safe()`.
Registration preserves the original order, including repeated headers.
The PHP arrays are still rebuilt for each request.

### The header naming rule

```
X-Test          → HTTP_X_TEST
Accept-Encoding → HTTP_ACCEPT_ENCODING
Content-Type    → CONTENT_TYPE      (no HTTP_ prefix)
Content-Length  → CONTENT_LENGTH    (no HTTP_ prefix)
```

Those two exceptions are CGI/1.1, not an oversight. Unit-tested in
`serve.rs`, because getting them wrong breaks content negotiation in ways that
only show up on POST.

## `$_GET`

From `SG(request_info).query_string`. PHP parses it, including array syntax.

## `$_POST`

From the SAPI's `read_post` callback, which the child answers from the body the
master forwarded. Requires `SG(server_context)` to be non-NULL — see
[the warm request mechanism](warm-request-mechanism.md).

## `$_COOKIE`

From the SAPI's `read_cookies` callback, which returns the raw `Cookie` header.
The Rust request buffer keeps the cookie string alive until SAPI deactivation
or request shutdown. PHP borrows a separate copy from the one used to
build `$_SERVER`, so parsing the cookie cannot change the server variable.

## `$_FILES`

Populated by PHP's own rfc1867 multipart handler during `sapi_activate()`,
from the same body buffer as `$_POST`. Uploads land in `upload_tmp_dir`.

PHP cleans up unmoved files at SAPI deactivation. A worker deactivates the
previous request as the next one starts. A killed child can leave temporary
files behind, so monitor disk usage as well as heap usage.

## `$_SESSION`

Not a superglobal that gets rebuilt — module state with a lifecycle. See
[the warm request mechanism](warm-request-mechanism.md), which documents the
cross-user leak this caused and how the runtime prevents it.

## Response headers and status

PHP's `header()` and `http_response_code()` reach the client through the SAPI's
`send_headers` callback, which walks `sapi_headers->headers` and forwards each
line plus the status code. A header line without a colon is dropped rather than
emitted, because an invalid response is worse than a missing header.
