//! Scripts execute inside a request and their output is captured.

/// Starts the engine at most once for this test binary.
///
/// `phrust-sys` is the raw layer and deliberately does not guard against a
/// second `init`; that guard belongs in `phrust-php`. Tests share a process,
/// so they need their own.
/// Absolute path to a workspace fixture.
///
/// Cargo runs integration tests with the *crate* root as the working
/// directory, not the workspace root, so relative fixture paths do not resolve.
fn fixture(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn engine() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| phrust_sys::init("").expect("engine init"));
}

#[test]
fn executes_a_script_and_captures_output() {
    engine();
    phrust_sys::request_startup().expect("request startup");
    phrust_sys::execute_file(&fixture("fixtures/hello/index.php")).expect("execute");
    let output = String::from_utf8(phrust_sys::take_output()).expect("utf8 output");
    phrust_sys::request_shutdown();

    assert!(
        output.starts_with("hello from php 8."),
        "unexpected output: {output:?}"
    );
}

#[test]
fn a_php_fatal_error_is_contained() {
    engine();
    phrust_sys::request_startup().expect("request startup");
    let result = phrust_sys::execute_file(&fixture("fixtures/fatal/index.php"));
    let _ = phrust_sys::take_output();
    phrust_sys::request_shutdown();

    assert!(result.is_err(), "a fatal error must not report success");
}
