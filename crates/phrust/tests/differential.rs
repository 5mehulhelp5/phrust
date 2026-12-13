//! Differential testing against a reference PHP SAPI.
//!
//! "Is our `$_SERVER` right?" is not answerable by inspection. Instead the same
//! fixture is served by phrust and by `php-cgi`, and the request variables PHP
//! produced are diffed. PHP's own parsers are the oracle, so divergence in the
//! awkward cases — array syntax, repeated keys, encoding, multipart — shows up
//! as a failing test rather than as a bug report from a real application.
//!
//! `php-cgi` rather than `php-fpm`: fpm's request-variable handling is derived
//! from the cgi SAPI, and cgi needs no FastCGI client to drive it. See
//! `docs/internals/differential-testing.md`.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

/// `$_SERVER` keys that legitimately differ between any two SAPIs.
const EXEMPT: &[&str] = &[
    // Wall-clock, different by construction.
    "REQUEST_TIME",
    "REQUEST_TIME_FLOAT",
    // Identifies the server, so it must differ.
    "SERVER_SOFTWARE",
    // cgi-only: the flag that tells php-cgi it was invoked by a web server.
    "REDIRECT_STATUS",
    // cgi derives these from its own invocation.
    "PATH_TRANSLATED",
    "ORIG_PATH_TRANSLATED",
    "ORIG_SCRIPT_FILENAME",
    "ORIG_SCRIPT_NAME",
    "ORIG_PATH_INFO",
    "PATH_INFO",
];

fn parse(body: &str) -> BTreeMap<String, String> {
    body.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

/// Runs the fixture through phrust over HTTP.
fn through_phrust(args: &[&str]) -> BTreeMap<String, String> {
    let output = std::process::Command::new("curl")
        // -g disables curl's URL globbing, which would otherwise eat the
        // `list[]=x` array syntax this test exists to exercise.
        .args(["-s", "-g", "--max-time", "20"])
        .args(args)
        .output()
        .expect("curl");
    parse(&String::from_utf8_lossy(&output.stdout))
}

/// Runs the fixture through php-cgi with an explicit CGI environment.
fn through_php_cgi(env: &BTreeMap<String, String>, body: &[u8]) -> BTreeMap<String, String> {
    let mut child = std::process::Command::new("php-cgi")
        .env_clear()
        .env("REDIRECT_STATUS", "1")
        .envs(env)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("php-cgi");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(body)
        .expect("write body");
    let output = child.wait_with_output().expect("php-cgi output");
    let text = String::from_utf8_lossy(&output.stdout);
    // CGI output is headers, a blank line, then the body.
    let body = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .map(|(_, body)| body)
        .unwrap_or(&text);
    parse(body)
}

/// The CGI environment phrust reported, replayed into php-cgi so both SAPIs
/// receive identical raw material.
fn cgi_env_from(phrust: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    const PASSED: &[&str] = &[
        "REQUEST_METHOD",
        "REQUEST_URI",
        "QUERY_STRING",
        "SCRIPT_NAME",
        "SCRIPT_FILENAME",
        "DOCUMENT_ROOT",
        "SERVER_PROTOCOL",
        "SERVER_NAME",
        "SERVER_PORT",
        "REMOTE_ADDR",
        "GATEWAY_INTERFACE",
        "CONTENT_TYPE",
        "CONTENT_LENGTH",
    ];
    phrust
        .iter()
        .filter_map(|(key, value)| {
            let name = key.strip_prefix("SERVER.")?;
            (PASSED.contains(&name) || name.starts_with("HTTP_"))
                .then(|| (name.to_owned(), value.clone()))
        })
        .collect()
}

/// Compares the two dumps, returning human-readable differences.
fn differences(
    phrust: &BTreeMap<String, String>,
    reference: &BTreeMap<String, String>,
) -> Vec<String> {
    // Keys inherited from the process environment are not request data, and
    // php-cgi is run with a cleared environment.
    let inherited: HashSet<String> = std::env::vars().map(|(key, _)| key).collect();

    let interesting = |key: &str| -> bool {
        match key.strip_prefix("SERVER.") {
            Some(name) => !EXEMPT.contains(&name) && !inherited.contains(name),
            // $_GET, $_POST, $_COOKIE, $_FILES are compared in full: they are
            // pure functions of the raw material both SAPIs were given.
            None => true,
        }
    };

    let mut keys: Vec<&String> = phrust.keys().chain(reference.keys()).collect();
    keys.sort();
    keys.dedup();

    keys.into_iter()
        .filter(|key| interesting(key))
        .filter_map(|key| match (phrust.get(key), reference.get(key)) {
            (Some(ours), Some(theirs)) if ours != theirs => {
                Some(format!("{key}: phrust={ours:?} php-cgi={theirs:?}"))
            }
            (Some(ours), None) => Some(format!("{key}: phrust={ours:?} php-cgi=<missing>")),
            (None, Some(theirs)) => Some(format!("{key}: phrust=<missing> php-cgi={theirs:?}")),
            _ => None,
        })
        .collect()
}

fn start(port: u16) -> std::process::Child {
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/differential/dump.php"),
            "--children",
            "2",
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let ok = std::process::Command::new("curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                &format!("http://127.0.0.1:{port}/"),
            ])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ok {
            return server;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    server.kill().ok();
    server.wait().ok();
    panic!("server never became ready");
}

#[test]
fn phrust_and_php_cgi_agree_on_request_variables() {
    let port = 18110;
    let base = format!("http://127.0.0.1:{port}");
    let mut server = start(port);

    // Deliberately awkward: array syntax, a repeated key, percent-encoding,
    // a plus sign, an empty value, and a multi-cookie header.
    let query = "a=1&a=2&list[]=x&list[]=y&map[k][j]=deep&enc=%C3%A9%20caf%C3%A9&plus=a+b&empty=";
    let get = through_phrust(&[
        "-H",
        "X-Test: hello",
        "-H",
        "Accept-Encoding: gzip",
        "-b",
        "sid=abc123; theme=dark; empty=",
        &format!("{base}/orders?{query}"),
    ]);
    let get_reference = through_php_cgi(&cgi_env_from(&get), b"");

    // The same awkwardness in a urlencoded body.
    let form = "name=jakub&tags[]=one&tags[]=two&nested[a][b]=deep&enc=%C3%A9&plus=a+b&empty=";
    let post = through_phrust(&["-d", form, &format!("{base}/checkout")]);
    let post_reference = through_php_cgi(&cgi_env_from(&post), form.as_bytes());

    server.kill().ok();
    server.wait().ok();

    // Guard against a vacuous pass: the dumps must actually contain data.
    assert!(
        get.keys().filter(|key| key.starts_with("GET.")).count() >= 6,
        "the GET dump looks empty, so the diff below would prove nothing: {get:#?}"
    );
    assert!(
        post.keys().filter(|key| key.starts_with("POST.")).count() >= 6,
        "the POST dump looks empty: {post:#?}"
    );
    assert!(
        !get_reference.is_empty() && !post_reference.is_empty(),
        "php-cgi produced nothing, so it is not acting as an oracle"
    );

    let get_diff = differences(&get, &get_reference);
    assert!(
        get_diff.is_empty(),
        "GET request variables differ from php-cgi:\n  {}",
        get_diff.join("\n  ")
    );

    let post_diff = differences(&post, &post_reference);
    assert!(
        post_diff.is_empty(),
        "POST request variables differ from php-cgi:\n  {}",
        post_diff.join("\n  ")
    );
}

#[test]
fn the_comparison_detects_real_differences() {
    // Without this, `differences()` returning an empty vec above would be
    // indistinguishable from a comparison that cannot see anything.
    let ours = BTreeMap::from([
        ("GET.a".to_owned(), "1".to_owned()),
        ("GET.only_ours".to_owned(), "x".to_owned()),
        ("POST.name".to_owned(), "jakub".to_owned()),
        ("SERVER.REQUEST_TIME".to_owned(), "111".to_owned()),
        ("SERVER.REQUEST_METHOD".to_owned(), "GET".to_owned()),
    ]);
    let theirs = BTreeMap::from([
        ("GET.a".to_owned(), "2".to_owned()),
        ("POST.name".to_owned(), "jakub".to_owned()),
        ("GET.only_theirs".to_owned(), "y".to_owned()),
        ("SERVER.REQUEST_TIME".to_owned(), "222".to_owned()),
        ("SERVER.REQUEST_METHOD".to_owned(), "POST".to_owned()),
    ]);

    let found = differences(&ours, &theirs);

    assert!(
        found.iter().any(|line| line.starts_with("GET.a:")),
        "a differing value must be reported: {found:?}"
    );
    assert!(
        found.iter().any(|line| line.contains("only_ours")),
        "a key missing from the reference must be reported: {found:?}"
    );
    assert!(
        found.iter().any(|line| line.contains("only_theirs")),
        "a key missing from phrust must be reported: {found:?}"
    );
    assert!(
        found.iter().any(|line| line.contains("REQUEST_METHOD")),
        "a differing $_SERVER value must be reported: {found:?}"
    );
    assert!(
        !found.iter().any(|line| line.contains("REQUEST_TIME:")),
        "exempt keys must be ignored even when they differ: {found:?}"
    );
    assert!(
        !found.iter().any(|line| line.starts_with("POST.name:")),
        "matching values must not be reported: {found:?}"
    );
}

#[test]
fn phrust_and_php_cgi_agree_on_multipart_uploads() {
    let port = 18111;
    let base = format!("http://127.0.0.1:{port}");
    let mut server = start(port);

    // The body is built by hand rather than with curl's -F, so php-cgi can be
    // given byte-for-byte the same input.
    const BOUNDARY: &str = "phrustDiffBoundary";
    let body = format!(
        "--{BOUNDARY}\r\n\
         Content-Disposition: form-data; name=\"field\"\r\n\r\n\
         plain-value\r\n\
         --{BOUNDARY}\r\n\
         Content-Disposition: form-data; name=\"tags[]\"\r\n\r\n\
         one\r\n\
         --{BOUNDARY}\r\n\
         Content-Disposition: form-data; name=\"tags[]\"\r\n\r\n\
         two\r\n\
         --{BOUNDARY}\r\n\
         Content-Disposition: form-data; name=\"upload\"; filename=\"invoice.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n\
         hello upload\r\n\
         --{BOUNDARY}--\r\n"
    );
    let content_type = format!("multipart/form-data; boundary={BOUNDARY}");

    let ours = through_phrust(&[
        "-H",
        &format!("Content-Type: {content_type}"),
        "--data-binary",
        &body,
        &format!("{base}/upload"),
    ]);
    let reference = through_php_cgi(&cgi_env_from(&ours), body.as_bytes());

    server.kill().ok();
    server.wait().ok();

    assert!(
        ours.contains_key("FILES.upload.name"),
        "phrust did not populate $_FILES: {ours:#?}"
    );
    assert!(
        reference.contains_key("FILES.upload.name"),
        "php-cgi did not populate $_FILES, so it is not acting as an oracle: {reference:#?}"
    );

    let diff = differences(&ours, &reference);
    assert!(
        diff.is_empty(),
        "multipart request variables differ from php-cgi:\n  {}",
        diff.join("\n  ")
    );
}
