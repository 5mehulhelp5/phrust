//! Can SAPI-side request state be cycled without destroying the warm heap?
//!
//! `php_request_shutdown()` tears down the executor and frees the request
//! arena, taking the booted application with it (see `request_cycle.rs`).
//! `sapi_activate()` resets only SAPI-side state: headers, the POST plumbing,
//! `headers_sent`. If that can be cycled safely, each request can get correct
//! SAPI state while the application stays booted.
//!
//! This test lives in its own binary because PHP engine startup is
//! process-global and must happen exactly once.

fn fixture(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn warm_heap_survives_a_sapi_cycle() {
    phrust_sys::init("").expect("engine init");

    phrust_sys::request_startup().expect("boot request");
    phrust_sys::execute_file(&fixture("fixtures/cycle/boot.php")).expect("boot");
    let _ = phrust_sys::take_output();

    // Two cycles, because a bug that only shows on reuse would be missed by one.
    for round in 1..=2 {
        phrust_sys::begin_request(&phrust_sys::RequestInfo {
            method: "GET".into(),
            uri: "/".into(),
            query: String::new(),
            content_type: None,
            cookies: None,
            server_vars: Vec::new(),
            body: Vec::new(),
        })
        .expect("SAPI cycle");

        phrust_sys::execute_file(&fixture("fixtures/cycle/check.php")).expect("check");
        let after = String::from_utf8(phrust_sys::take_output()).unwrap();
        println!("  round {round}: {after}");
        assert_eq!(
            after, "BOOTED CLASS_PRESENT OBJECT_alive",
            "the warm heap must survive a SAPI cycle (round {round})"
        );
    }
}
