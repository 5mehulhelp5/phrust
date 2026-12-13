//! Contain a fatal PHP error in its own process.

#[test]
fn a_php_fatal_error_is_contained() {
    phrust_sys::init("").expect("engine init");
    phrust_sys::request_startup().expect("request startup");
    let result = phrust_sys::execute_file(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/fatal/index.php"
    ));
    let _ = phrust_sys::take_output();
    phrust_sys::request_shutdown();

    assert!(result.is_err(), "a fatal error must not report success");
}
