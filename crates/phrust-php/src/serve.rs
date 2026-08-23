//! Turning an HTTP request into a PHP request, and PHP's output into a response.
//!
//! This is where CGI's `$_SERVER` conventions live. The child stays thin: it
//! moves bytes, and this module knows what PHP expects to find.

use std::path::Path;

use phrust_sys::{RequestEnd, RequestInfo, ResponseParts};

use crate::interpreter::PhpError;

/// One HTTP request, as the master received it.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    /// HTTP method, uppercase.
    pub method: String,
    /// Path component of the request target.
    pub uri: String,
    /// Raw query string, without the leading `?`.
    pub query: String,
    /// Request headers, in the order received.
    pub headers: Vec<(String, String)>,
    /// Request body.
    pub body: Vec<u8>,
    /// Peer address, for `REMOTE_ADDR`.
    pub remote_addr: String,
    /// Value for `SCRIPT_NAME`, or empty to derive it from the script's name.
    pub script_name: String,
    /// Value for `PATH_INFO`; empty when the script was addressed directly.
    pub path_info: String,
}

/// Translates a header name to its CGI `$_SERVER` key.
///
/// `Content-Type` and `Content-Length` are the two headers CGI exposes without
/// the `HTTP_` prefix; everything else gets it.
fn cgi_key(name: &str) -> String {
    let upper: String = name
        .chars()
        .map(|c| if c == '-' { '_' } else { c.to_ascii_uppercase() })
        .collect();
    match upper.as_str() {
        "CONTENT_TYPE" | "CONTENT_LENGTH" => upper,
        _ => format!("HTTP_{upper}"),
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// The result of serving one request.
#[derive(Debug)]
pub struct Served {
    /// Status, headers and body to send to the client.
    pub parts: ResponseParts,
    /// Whether PHP bailed out — a fatal error, or `exit()`.
    ///
    /// The shim contains the bailout, but the engine's state afterwards is not
    /// trustworthy, so the child serves this response and then exits rather
    /// than reusing a possibly-inconsistent interpreter.
    pub php_failed: bool,
}

/// Serves one request through the already-booted interpreter.
///
/// `script` must be absolute; the caller resolves it once rather than per
/// request. `end` decides whether PHP's shutdown sequence runs — see
/// [`RequestEnd`].
pub fn serve(
    request: &HttpRequest,
    script: &Path,
    end: RequestEnd,
) -> Result<Served, PhpError> {
    let (info, script_path) = build(request, script)?;

    phrust_sys::begin_request(&info)?;
    let executed = phrust_sys::execute_file(&script_path);
    // Finish the request even when the script failed: PHP has written its error
    // message to the output buffer and the client should receive it, and on a
    // final request shutdown must still run.
    let mut parts = phrust_sys::finish_request(end);

    let php_failed = executed.is_err();
    if php_failed && parts.status < 400 {
        // PHP sets 500 itself when it reports a fatal, so this is only a
        // backstop for the paths where it did not get that far.
        parts.status = 500;
    }
    Ok(Served { parts, php_failed })
}

/// Serves one request through a complete PHP request cycle, as php-fpm does.
///
/// The child stays alive; the *request* is what gets torn down. Everything
/// userland created is destroyed afterwards, so an application that assumes one
/// request per process works unchanged — which is what makes long-lived workers
/// usable with Magento and Symfony.
pub fn serve_isolated(request: &HttpRequest, script: &Path) -> Result<Served, PhpError> {
    let (info, script_path) = build(request, script)?;

    // A PHP fatal comes back as a complete response: the error output is in
    // the body and PHP has set 500. This used to substitute an empty body for
    // it, which turned every application error into a blank 500 page.
    let mut parts = phrust_sys::serve_isolated(&info, &script_path)?;
    if parts.status == 0 {
        parts.status = 500;
    }
    Ok(Served {
        parts,
        // The request cycle already reset everything, so the child is clean.
        php_failed: false,
    })
}

/// Builds the PHP-facing request info and resolved script path.
pub fn request_info(request: &HttpRequest, script: &Path) -> Result<RequestInfo, PhpError> {
    build(request, script).map(|(mut info, _)| {
        // The only way a worker script can tell which mode it is running under.
        //
        // `function_exists('phrust_handle_request')` cannot answer it: the
        // function is registered by the extension in every mode. FrankenPHP has
        // the identical trap with `frankenphp_handle_request()`, and the
        // applications that care about it — a resident Magento worker, say —
        // refuse to boot at all rather than run in the wrong one. They need
        // something to refuse on.
        info.server_vars
            .push(("PHRUST_WORKER".to_owned(), "1".to_owned()));
        info
    })
}

/// The `$_SERVER` entries the non-worker path produces, for tests.
///
/// `serve` and `serve_isolated` execute PHP, so a test cannot ask them what
/// they would have set without running an interpreter.
#[cfg(test)]
fn serve_vars_for_test(
    request: &HttpRequest,
    script: &Path,
) -> Result<Vec<(String, String)>, PhpError> {
    build(request, script).map(|(info, _)| info.server_vars)
}

fn build(request: &HttpRequest, script: &Path) -> Result<(RequestInfo, String), PhpError> {
    let script_path = script
        .to_str()
        .ok_or_else(|| PhpError::Path(script.display().to_string()))?;
    let script_name = if request.script_name.is_empty() {
        script
            .file_name()
            .map(|name| format!("/{}", name.to_string_lossy()))
            .unwrap_or_else(|| "/index.php".to_owned())
    } else {
        request.script_name.clone()
    };
    // The document root is the script's path with its SCRIPT_NAME suffix
    // removed — not the script's own directory, which is what this used to
    // report. For /sub/index.php that named `<root>/sub` as the document root,
    // which is wrong for anything that reads $_SERVER['DOCUMENT_ROOT'] and
    // wrong for the .user.ini walk, which starts there.
    //
    // With no SCRIPT_NAME there is no document root to speak of: the child runs
    // one fixed handler and nothing is being served from a tree.
    let document_root = script_path
        .strip_suffix(script_name.as_str())
        .map(|root| root.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| {
            script
                .parent()
                .map(|dir| dir.display().to_string())
                .unwrap_or_default()
        });

    let request_uri = if request.query.is_empty() {
        request.uri.clone()
    } else {
        format!("{}?{}", request.uri, request.query)
    };

    let host = header(&request.headers, "host").unwrap_or("localhost");
    let (server_name, server_port) = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => (name, port),
        _ => (host, "80"),
    };

    let mut server_vars = vec![
        ("REQUEST_METHOD".to_owned(), request.method.clone()),
        ("REQUEST_URI".to_owned(), request_uri),
        ("QUERY_STRING".to_owned(), request.query.clone()),
        ("SCRIPT_NAME".to_owned(), script_name.clone()),
        // PHP_SELF is SCRIPT_NAME plus PATH_INFO, which is what routers read.
        (
            "PHP_SELF".to_owned(),
            format!("{script_name}{}", request.path_info),
        ),
        ("SCRIPT_FILENAME".to_owned(), script_path.to_owned()),
        ("DOCUMENT_ROOT".to_owned(), document_root),
        ("SERVER_PROTOCOL".to_owned(), "HTTP/1.1".to_owned()),
        (
            "SERVER_SOFTWARE".to_owned(),
            concat!("phrust/", env!("CARGO_PKG_VERSION")).to_owned(),
        ),
        ("SERVER_NAME".to_owned(), server_name.to_owned()),
        ("SERVER_PORT".to_owned(), server_port.to_owned()),
        ("REMOTE_ADDR".to_owned(), request.remote_addr.clone()),
        ("GATEWAY_INTERFACE".to_owned(), "CGI/1.1".to_owned()),
    ];
    if !request.path_info.is_empty() {
        server_vars.push(("PATH_INFO".to_owned(), request.path_info.clone()));
    }
    for (name, value) in &request.headers {
        server_vars.push((cgi_key(name), value.clone()));
    }

    Ok((
        RequestInfo {
            method: request.method.clone(),
            uri: request.uri.clone(),
            query: request.query.clone(),
            content_type: header(&request.headers, "content-type").map(str::to_owned),
            cookies: header(&request.headers, "cookie").map(str::to_owned),
            server_vars,
            body: request.body.clone(),
        },
        script_path.to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::{cgi_key, request_info, serve_vars_for_test};
    use crate::HttpRequest;
    use std::path::Path;

    fn request() -> HttpRequest {
        HttpRequest {
            method: "GET".to_owned(),
            uri: "/".to_owned(),
            query: String::new(),
            headers: Vec::new(),
            body: Vec::new(),
            remote_addr: "127.0.0.1".to_owned(),
            script_name: String::new(),
            path_info: String::new(),
        }
    }

    fn var<'a>(vars: &'a [(String, String)], key: &str) -> Option<&'a str> {
        vars.iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn a_worker_request_is_marked_as_one() {
        // A worker script cannot detect worker mode any other way.
        // `function_exists('phrust_handle_request')` is true in every mode,
        // because the function is registered by the extension — the same trap
        // FrankenPHP has with frankenphp_handle_request(). Without a marker, a
        // worker script pointed at the wrong mode has nothing to refuse on.
        let info = request_info(&request(), Path::new("/srv/app/worker.php")).expect("built");
        assert_eq!(var(&info.server_vars, "PHRUST_WORKER"), Some("1"));
    }

    #[test]
    fn a_non_worker_request_is_not_marked() {
        // request-cycle and fork-per-request must not claim to be workers, or
        // the marker means nothing.
        let vars = serve_vars_for_test(&request(), Path::new("/srv/app/index.php")).expect("built");
        assert_eq!(var(&vars, "PHRUST_WORKER"), None);
    }

    #[test]
    fn content_headers_lose_the_http_prefix() {
        assert_eq!(cgi_key("Content-Type"), "CONTENT_TYPE");
        assert_eq!(cgi_key("content-length"), "CONTENT_LENGTH");
    }

    #[test]
    fn other_headers_keep_it() {
        assert_eq!(cgi_key("X-Test"), "HTTP_X_TEST");
        assert_eq!(cgi_key("Accept-Encoding"), "HTTP_ACCEPT_ENCODING");
    }
}
