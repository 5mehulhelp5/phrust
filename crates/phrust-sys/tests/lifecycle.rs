//! The engine must start, report its version, and stop.

#[test]
fn engine_starts_reports_version_and_stops() {
    phrust_sys::init("").expect("engine init");
    let version = phrust_sys::php_version();
    assert!(
        version.starts_with("8."),
        "unexpected PHP version: {version}"
    );
    phrust_sys::shutdown();
}
