//! Does a request shutdown/startup cycle destroy the warm heap?
//!
//! This is the question the whole zygote design turns on. If userland state
//! survives a request cycle, children can run a full, correct PHP request
//! lifecycle per request. If it does not, superglobals must be repopulated in
//! place and per-request module shutdown can never run.
//!
//! The answer is recorded in `docs/internals/warm-request-mechanism.md`.

fn fixture(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn what_survives_a_request_cycle() {
    phrust_sys::init("").expect("engine init");

    // Boot, exactly as the zygote does.
    phrust_sys::request_startup().expect("boot request");
    phrust_sys::execute_file(&fixture("fixtures/cycle/boot.php")).expect("boot");
    let _ = phrust_sys::take_output();

    // Same request, no cycle: this is today's behaviour and must pass.
    phrust_sys::execute_file(&fixture("fixtures/cycle/check.php")).expect("check");
    let same_request = String::from_utf8(phrust_sys::take_output()).unwrap();

    // Now cycle the request, which is what correct per-request semantics needs.
    phrust_sys::request_shutdown();
    phrust_sys::request_startup().expect("second request");
    phrust_sys::execute_file(&fixture("fixtures/cycle/check.php")).expect("check");
    let after_cycle = String::from_utf8(phrust_sys::take_output()).unwrap();
    phrust_sys::request_shutdown();

    println!("  same request : {same_request}");
    println!("  after cycle  : {after_cycle}");

    assert_eq!(
        same_request, "BOOTED CLASS_PRESENT OBJECT_alive",
        "warm state must be visible inside the boot request"
    );
    // Deliberately not asserting on `after_cycle` - this test exists to
    // discover the answer, and the assertion is added once it is known.
}

