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
    assert!(
        std::ptr::eq(first, second),
        "boot must return the same engine"
    );

    let mut request = first.begin_request().expect("begin request");
    assert!(first.begin_request().is_err(), "nested requests must fail");
    std::thread::spawn(move || {
        assert!(Interpreter::boot("").is_err());
        assert!(first.begin_request().is_err());
    })
    .join()
    .unwrap();
    let output = request
        .execute(&fixture("fixtures/hello/index.php"))
        .expect("execute");

    assert!(String::from_utf8_lossy(&output).starts_with("hello from php 8."));
}
