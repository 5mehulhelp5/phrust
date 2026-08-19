//! Superglobals arrive intact over real HTTP, through the master and a child.

use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn curl(args: &[&str]) -> String {
    let output = std::process::Command::new("curl")
        .args(args)
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn wait_for_server(url: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if std::process::Command::new("curl")
            .args(["-s", "-o", "/dev/null", url])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("server never became ready");
}

fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no field {key} in:\n{body}"))
}

#[test]
fn superglobals_survive_the_full_http_path() {
    let port = "18091";
    let base = format!("http://127.0.0.1:{port}");

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/globals/dump.php"),
            "--children",
            "2",
            // Reuse children, so this also proves per-request isolation on a
            // warm child rather than only on a freshly forked one.
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");

    wait_for_server(&base);

    // --- GET with query string, custom header and a cookie ---
    let get = curl(&[
        "-s",
        "-i",
        "-H",
        "X-Test: hello",
        "-b",
        "sid=abc123",
        &format!("{base}/orders?a=1&b=two"),
    ]);

    // --- POST form data on the same warm children ---
    let post = curl(&[
        "-s",
        "-d",
        "name=jakub&qty=3",
        &format!("{base}/checkout"),
    ]);

    // --- multipart upload ---
    let upload = curl(&[
        "-s",
        "-F",
        "field=plain-value",
        "-F",
        "upload=@Cargo.toml;filename=invoice.txt",
        &format!("{base}/upload"),
    ]);

    server.kill().ok();
    server.wait().ok();

    // Status line and headers PHP set must reach the client.
    assert!(
        get.starts_with("HTTP/1.1 201"),
        "http_response_code() did not reach the client:\n{get}"
    );
    assert!(
        get.to_lowercase().contains("x-phrust: yes"),
        "header() did not reach the client:\n{get}"
    );

    assert_eq!(field(&get, "method"), "GET");
    assert_eq!(field(&get, "uri"), "/orders?a=1&b=two");
    assert_eq!(field(&get, "query"), "a=1&b=two");
    assert_eq!(field(&get, "get.a"), "1");
    assert_eq!(field(&get, "get.b"), "two");
    assert_eq!(field(&get, "cookie.sid"), "abc123");
    assert_eq!(field(&get, "hdr"), "hello");
    assert_eq!(field(&get, "remote"), "127.0.0.1");
    assert_eq!(field(&get, "proto"), "HTTP/1.1");
    assert!(field(&get, "software").starts_with("phrust/"));
    assert_eq!(field(&get, "script"), "/dump.php");

    assert_eq!(field(&post, "method"), "POST");
    assert_eq!(field(&post, "post.name"), "jakub");
    assert_eq!(
        field(&post, "ctype"),
        "application/x-www-form-urlencoded",
        "CONTENT_TYPE must be exposed without the HTTP_ prefix"
    );
    // Isolation across requests on a reused child.
    assert_eq!(field(&post, "get.a"), "-", "$_GET leaked between requests");
    assert_eq!(
        field(&post, "cookie.sid"),
        "-",
        "$_COOKIE leaked between requests"
    );
    assert_eq!(field(&post, "hdr"), "-", "$_SERVER leaked between requests");

    assert_eq!(field(&upload, "files"), "upload", "$_FILES over HTTP");
    assert_eq!(field(&upload, "file.name"), "invoice.txt");
    assert_eq!(field(&upload, "post.field"), "plain-value");
}
