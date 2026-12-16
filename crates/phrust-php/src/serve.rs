//! Turning an HTTP request into a PHP request, and PHP's output into a response.
//!
//! This is where CGI's `$_SERVER` conventions live. The child stays thin: it
//! moves bytes, and this module knows what PHP expects to find.

use std::path::Path;

use phrust_sys::{
    NativeInput, RequestEnd, RequestFormat, RequestInfo, ResponseParts, WorkerRequest,
};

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

impl From<&HttpRequest> for HttpRequest {
    fn from(request: &HttpRequest) -> Self {
        request.clone()
    }
}

/// Translates a header name to its CGI `$_SERVER` key.
///
/// `Content-Type` and `Content-Length` are the two headers CGI exposes without
/// the `HTTP_` prefix; everything else gets it.
fn cgi_key(name: &str) -> String {
    let mut key = String::with_capacity(5 + name.len());
    key.push_str("HTTP_");
    key.extend(name.chars().map(|c| {
        if c == '-' {
            '_'
        } else {
            c.to_ascii_uppercase()
        }
    }));
    if matches!(&key[5..], "CONTENT_TYPE" | "CONTENT_LENGTH") {
        key.drain(..5);
    }
    key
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
    /// Whether the child must be retired after this response.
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
    request: impl Into<HttpRequest>,
    script: &Path,
    end: RequestEnd,
) -> Result<Served, PhpError> {
    let (info, script_path) = build(request.into(), script)?;

    info.begin()?;
    let executed = phrust_sys::execute_file(script_path);
    let mut parts = phrust_sys::finish_request(end);
    if executed.is_err() {
        parts.mark_failed();
    }
    Ok(Served {
        php_failed: parts.failed,
        parts,
    })
}

/// Serves one request through a complete PHP request cycle, as php-fpm does.
///
/// The child stays alive; the *request* is what gets torn down. Everything
/// userland created is destroyed afterwards, so an application that assumes one
/// request per process works unchanged — which is what makes long-lived workers
/// usable with Magento and Symfony.
pub fn serve_isolated(request: impl Into<HttpRequest>, script: &Path) -> Result<Served, PhpError> {
    let (info, script_path) = build(request.into(), script)?;

    let parts = info.serve_isolated(script_path)?;
    Ok(Served {
        php_failed: parts.failed,
        parts,
    })
}

/// Builds worker request info while preserving the original HTTP request.
pub fn request_info(request: &HttpRequest, script: &Path) -> Result<RequestInfo, PhpError> {
    request.clone().into_request_info(script)
}

impl HttpRequest {
    /// Move the request body and header values into a worker request.
    pub fn into_request_info(self, script: &Path) -> Result<RequestInfo, PhpError> {
        let (mut info, _) = build(self, script)?;
        // The extension registers phrust_handle_request in every mode.
        // Applications detect worker mode through this marker instead.
        info.server_vars
            .push(("PHRUST_WORKER".to_owned(), "1".to_owned()));
        Ok(info)
    }

    /// Build the representation selected by the worker's PHP entry point.
    pub fn into_worker_request(
        self,
        script: &Path,
        format: RequestFormat,
    ) -> Result<WorkerRequest, PhpError> {
        if format == RequestFormat::Cgi {
            return self.into_request_info(script).map(WorkerRequest::from);
        }
        // Keep the SAPI inputs required by PHP and .user.ini. Pass through
        // the HTTP fields without materialising a parallel CGI environment.
        let (script_path, script_name, document_root) = script_context(script, self.script_name)?;
        Ok(WorkerRequest {
            info: RequestInfo {
                method: self.method,
                uri: self.uri,
                query: self.query,
                content_type: header(&self.headers, "content-type").map(str::to_owned),
                cookies: header(&self.headers, "cookie").map(str::to_owned),
                server_vars: Vec::new(),
                body: self.body,
            },
            native: Some(NativeInput {
                headers: self.headers,
                remote_addr: self.remote_addr,
                document_root,
                script_filename: script_path.to_owned(),
                script_name,
                path_info: self.path_info,
            }),
        })
    }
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
    build(request.clone(), script).map(|(info, _)| info.server_vars)
}

fn script_context(script: &Path, name: String) -> Result<(&str, String, String), PhpError> {
    let script_path = script
        .to_str()
        .ok_or_else(|| PhpError::Path(script.display().to_string()))?;
    let script_name = if name.is_empty() {
        script
            .file_name()
            .map(|name| format!("/{}", name.to_string_lossy()))
            .unwrap_or_else(|| "/index.php".to_owned())
    } else {
        name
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

    Ok((script_path, script_name, document_root))
}

fn build(request: HttpRequest, script: &Path) -> Result<(RequestInfo, &str), PhpError> {
    let (script_path, script_name, document_root) = script_context(script, request.script_name)?;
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

    // Reserve room for the fixed CGI entries, PATH_INFO, the worker flag
    // and all headers without growing the array during construction.
    let mut server_vars = Vec::with_capacity(15 + request.headers.len());
    let mut php_self = String::with_capacity(script_name.len() + request.path_info.len());
    php_self.push_str(&script_name);
    php_self.push_str(&request.path_info);
    server_vars.extend([
        ("REQUEST_METHOD".to_owned(), request.method.clone()),
        ("REQUEST_URI".to_owned(), request_uri),
        ("QUERY_STRING".to_owned(), request.query.clone()),
        ("SCRIPT_NAME".to_owned(), script_name),
        ("PHP_SELF".to_owned(), php_self),
        ("SCRIPT_FILENAME".to_owned(), script_path.to_owned()),
        ("DOCUMENT_ROOT".to_owned(), document_root),
        ("SERVER_PROTOCOL".to_owned(), "HTTP/1.1".to_owned()),
        (
            "SERVER_SOFTWARE".to_owned(),
            concat!("phrust/", env!("CARGO_PKG_VERSION")).to_owned(),
        ),
        ("SERVER_NAME".to_owned(), server_name.to_owned()),
        ("SERVER_PORT".to_owned(), server_port.to_owned()),
        ("REMOTE_ADDR".to_owned(), request.remote_addr),
        ("GATEWAY_INTERFACE".to_owned(), "CGI/1.1".to_owned()),
    ]);
    if !request.path_info.is_empty() {
        server_vars.push(("PATH_INFO".to_owned(), request.path_info));
    }
    let content_type = header(&request.headers, "content-type").map(str::to_owned);
    let cookies = header(&request.headers, "cookie").map(str::to_owned);
    for (name, value) in request.headers {
        server_vars.push((cgi_key(&name), value));
    }

    Ok((
        RequestInfo {
            method: request.method,
            uri: request.uri,
            query: request.query,
            content_type,
            cookies,
            server_vars,
            body: request.body,
        },
        script_path,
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
    fn worker_moves_body_and_header_values_and_preserves_cgi_fields() {
        let mut req = request();
        req.uri = "/orders".into();
        req.query = "p=1".into();
        req.script_name = "/sub/index.php".into();
        req.path_info = "/orders".into();
        req.body = vec![0, 255, 1];
        req.headers = vec![
            ("Host".into(), "example.test:8090".into()),
            ("X-Label".into(), "abc".into()),
            ("cookie".into(), "id=first".into()),
            ("Cookie".into(), "id=second".into()),
        ];
        let body = req.body.as_ptr();
        let label = req.headers[1].1.as_ptr();
        let info = req
            .into_request_info(Path::new("/srv/app/sub/index.php"))
            .unwrap();
        assert_eq!(body, info.body.as_ptr());
        let vars = &info.server_vars;
        assert_eq!(label, var(vars, "HTTP_X_LABEL").unwrap().as_ptr());
        assert_eq!(var(vars, "DOCUMENT_ROOT"), Some("/srv/app"));
        assert_eq!(var(vars, "PHP_SELF"), Some("/sub/index.php/orders"));
        assert_eq!(var(vars, "REQUEST_URI"), Some("/orders?p=1"));
        assert_eq!(var(vars, "SERVER_PORT"), Some("8090"));
        assert_eq!(info.cookies.as_deref(), Some("id=first"));
        assert_eq!(vars.iter().filter(|(k, _)| k == "HTTP_COOKIE").count(), 2);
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
