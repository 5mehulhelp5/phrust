//! Superglobals are built per request, and do not leak between requests.
//!
//! This runs the zygote's shape: boot once inside a request that is never shut
//! down, then serve several requests by cycling SAPI state only.

use phrust_sys::RequestInfo;

fn fixture(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn base(method: &str, uri: &str, query: &str) -> RequestInfo {
    RequestInfo {
        method: method.to_owned(),
        uri: uri.to_owned(),
        query: query.to_owned(),
        content_type: None,
        cookies: None,
        server_vars: vec![
            ("REQUEST_METHOD".into(), method.into()),
            ("REQUEST_URI".into(), uri.into()),
            ("QUERY_STRING".into(), query.into()),
            ("SCRIPT_NAME".into(), "/dump.php".into()),
            ("SERVER_PROTOCOL".into(), "HTTP/1.1".into()),
            (
                "SERVER_SOFTWARE".into(),
                concat!("phrust/", env!("CARGO_PKG_VERSION")).into(),
            ),
            ("REMOTE_ADDR".into(), "10.0.0.7".into()),
        ],
        body: Vec::new(),
    }
}

fn serve(info: &RequestInfo) -> (u16, Vec<(String, String)>, String) {
    phrust_sys::begin_request(info).expect("begin request");
    phrust_sys::execute_file(&fixture("fixtures/globals/dump.php")).expect("execute");
    let parts = phrust_sys::finish_request(phrust_sys::RequestEnd::Reuse);
    (
        parts.status,
        parts.headers,
        String::from_utf8(parts.body).expect("utf8"),
    )
}

fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no field {key} in:\n{body}"))
}

#[test]
fn superglobals_are_per_request_and_do_not_leak() {
    phrust_sys::init("").expect("engine init");
    // The zygote's boot request, deliberately never shut down.
    phrust_sys::request_startup().expect("boot request");

    // --- request 1: GET with a query string, a cookie and a custom header ---
    let mut first = base("GET", "/orders?a=1&b=two", "a=1&b=two");
    first.cookies = Some("sid=abc123; theme=dark".into());
    first
        .server_vars
        .push(("HTTP_X_TEST".into(), "hello".into()));

    let (status, headers, body) = serve(&first);

    assert_eq!(status, 201, "http_response_code() must reach the master");
    assert!(
        headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("x-phrust") && value == "yes"),
        "header() must reach the master: {headers:?}"
    );
    assert_eq!(field(&body, "method"), "GET");
    assert_eq!(field(&body, "uri"), "/orders?a=1&b=two");
    assert_eq!(field(&body, "get.a"), "1");
    assert_eq!(field(&body, "get.b"), "two");
    assert_eq!(field(&body, "cookie.sid"), "abc123");
    assert_eq!(field(&body, "hdr"), "hello");
    assert_eq!(field(&body, "remote"), "10.0.0.7");
    assert_eq!(field(&body, "proto"), "HTTP/1.1");

    // --- request 2: a POST on the SAME child, with none of request 1's data ---
    let mut second = base("POST", "/checkout", "");
    second.content_type = Some("application/x-www-form-urlencoded".into());
    second.body = b"name=jakub&qty=3".to_vec();
    second.server_vars.push((
        "CONTENT_TYPE".into(),
        "application/x-www-form-urlencoded".into(),
    ));

    let (status, _, body) = serve(&second);

    assert_eq!(status, 201);
    assert_eq!(field(&body, "method"), "POST");
    assert_eq!(field(&body, "post.name"), "jakub");
    // The point of the test: request 1 must be invisible from request 2.
    assert_eq!(field(&body, "get.a"), "-", "$_GET leaked between requests");
    assert_eq!(
        field(&body, "cookie.sid"),
        "-",
        "$_COOKIE leaked between requests"
    );
    assert_eq!(field(&body, "hdr"), "-", "$_SERVER leaked between requests");

    // Force both descriptor and string storage to grow, then reuse the
    // storage. PHP normalizes dots, and the last duplicate wins.
    let mut large = base("GET", "/large", "");
    for i in 0..150 {
        large
            .server_vars
            .push((format!("HTTP_X_{i}"), "v".repeat(1024)));
    }
    large.server_vars.extend([
        ("HTTP_X_TEST".into(), "first".into()),
        ("HTTP_X.TEST".into(), "normalized\0ignored".into()),
    ]);
    let (_, _, body) = serve(&large);
    assert_eq!(field(&body, "hdr"), "normalized");
    let mut small = base("GET", "/small", "");
    small.server_vars.extend([
        ("HTTP_X_TEST".into(), "duplicate".into()),
        ("HTTP_X_TEST".into(), "last".into()),
    ]);
    let (_, _, body) = serve(&small);
    assert_eq!(field(&body, "hdr"), "last");
    assert_eq!(field(&body, "uri"), "/small");
    let (_, _, body) = serve(&base("GET", "/", ""));
    assert_eq!(field(&body, "hdr"), "-");
}
