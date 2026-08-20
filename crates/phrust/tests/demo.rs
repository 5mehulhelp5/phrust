//! The full path: HTTP in, warm PHP out.

use std::collections::HashSet;
use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn curl(url: &str) -> Option<String> {
    let output = std::process::Command::new("curl")
        .args(["-sf", url])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn wait_for_server(url: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if curl(url).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("server never became ready");
}

fn get(url: &str) -> String {
    curl(url).expect("request failed")
}

#[test]
fn http_requests_are_served_by_warm_children() {
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            "127.0.0.1:18080",
            "--boot",
            &workspace("fixtures/warm/boot.php"),
            "--handler",
            &workspace("fixtures/warm/handler.php"),
            "--children",
            "4",
            // "Warm children" means a heap inherited through fork(), which is
            // what a boot script produces and only this model keeps.
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");

    wait_for_server("http://127.0.0.1:18080/");

    let responses: Vec<String> = (0..20).map(|_| get("http://127.0.0.1:18080/")).collect();

    // Every request must be far faster than the 300ms bootstrap in boot.php.
    let started = Instant::now();
    let _ = get("http://127.0.0.1:18080/");
    let elapsed = started.elapsed();

    server.kill().ok();
    server.wait().ok();

    let boot_ids: HashSet<&str> = responses
        .iter()
        .map(|r| r.split_whitespace().next().expect("boot_id field"))
        .collect();

    assert_eq!(
        boot_ids.len(),
        1,
        "the bootstrap ran more than once: {boot_ids:?}"
    );
    assert!(
        elapsed < Duration::from_millis(150),
        "a request took {elapsed:?}, which suggests the bootstrap is being re-run"
    );
}
