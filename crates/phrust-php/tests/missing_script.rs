//! A separate test process gives PHP one owning thread.

use phrust_php::Interpreter;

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
