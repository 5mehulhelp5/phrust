//! Scripts execute inside a request and their output is captured.

/// Absolute path to a workspace fixture.
///
/// Cargo runs integration tests with the *crate* root as the working
/// directory, not the workspace root, so relative fixture paths do not resolve.
fn fixture(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn executes_a_script_and_captures_output() {
    phrust_sys::init("").expect("engine init");
    phrust_sys::request_startup().expect("request startup");
    phrust_sys::execute_file(&fixture("fixtures/hello/index.php")).expect("execute");
    let output = String::from_utf8(phrust_sys::take_output()).expect("utf8 output");
    phrust_sys::request_shutdown();

    assert!(
        output.starts_with("hello from php 8."),
        "unexpected output: {output:?}"
    );
}
