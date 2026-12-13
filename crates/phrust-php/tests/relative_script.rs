//! A separate test process gives PHP one owning thread.

use phrust_php::Interpreter;

#[test]
fn relative_script_paths_resolve() {
    // Regression: `php_execute_script()` chdirs into the script's directory
    // before opening it, so a relative path used to be resolved twice and fail.
    // Integration tests run with the crate root as the working directory.
    let engine = Interpreter::boot("").expect("boot");
    let mut request = engine.begin_request().expect("begin request");

    let output = request
        .execute(std::path::Path::new("../../fixtures/hello/index.php"))
        .expect("a relative path must resolve");

    assert!(String::from_utf8_lossy(&output).starts_with("hello from php 8."));
}
