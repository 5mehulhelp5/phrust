//! The safe wrapper boots once and executes scripts.

use phrust_php::Interpreter;

/// Absolute path to a workspace fixture; see the note in `phrust-sys` tests.
fn fixture(relative: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR")))
}

#[test]
fn boot_is_idempotent_and_scripts_execute() {
    let first = Interpreter::boot("").expect("boot");
    let second = Interpreter::boot("").expect("boot is idempotent");
    assert!(std::ptr::eq(first, second), "boot must return the same engine");

    let mut request = first.begin_request().expect("begin request");
    let output = request
        .execute(&fixture("fixtures/hello/index.php"))
        .expect("execute");

    assert!(String::from_utf8_lossy(&output).starts_with("hello from php 8."));
}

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

#[test]
fn a_missing_script_names_the_path() {
    let engine = Interpreter::boot("").expect("boot");
    let mut request = engine.begin_request().expect("begin request");

    let error = request
        .execute(std::path::Path::new("does/not/exist.php"))
        .expect_err("a missing script must be an error");

    assert!(
        error.to_string().contains("does/not/exist.php"),
        "the error must name the path: {error}"
    );
}
