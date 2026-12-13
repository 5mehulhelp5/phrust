//! Magento under phrust.
//!
//! Magento is the hardest of the applications phrust targets and the reason
//! request-cycle exists: it runs unchanged there, and does not run in worker
//! mode at all. These tests pin the first fact, and pin the property that
//! worker mode breaks — that different URLs return different pages — so that
//! any future worker recipe has to satisfy it before it can be believed.
//!
//! Run with --ignored after following docs/testing-real-applications.md.

use std::path::PathBuf;
use std::time::{Duration, Instant};

fn app_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/magento")
}

struct Server {
    child: std::process::Child,
    port: u16,
}

impl Server {
    fn start(port: u16) -> Self {
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
            .args([
                "serve",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--docroot",
                app_root().join("pub").to_str().expect("utf-8 path"),
                "--mode",
                "request-cycle",
                "--children",
                "2",
            ])
            .spawn()
            .expect("spawn phrust");

        let server = Self { child, port };
        // Magento's first request is slow: it compiles and caches a great deal.
        let deadline = Instant::now() + Duration::from_secs(300);
        while Instant::now() < deadline {
            if server.get("/").1.contains("<title>") {
                return server;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let mut server = server;
        server.child.kill().ok();
        server.child.wait().ok();
        panic!("Magento never became ready");
    }

    /// Returns (status, body).
    fn get(&self, path: &str) -> (u16, String) {
        let output = std::process::Command::new("curl")
            .args([
                "-s",
                "--max-time",
                "60",
                "-w",
                "\n%{http_code}",
                &format!("http://127.0.0.1:{}{path}", self.port),
            ])
            .output()
            .expect("curl");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let (body, status) = text.rsplit_once('\n').unwrap_or(("", "0"));
        (status.trim().parse().unwrap_or(0), body.to_owned())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

fn title(body: &str) -> String {
    body.split_once("<title>")
        .and_then(|(_, rest)| rest.split_once('<'))
        .map(|(title, _)| title.trim().to_owned())
        .unwrap_or_else(|| "NO TITLE".to_owned())
}

#[test]
#[ignore = "requires a Magento installation, MariaDB and OpenSearch"]
fn magento_serves_its_storefront_unchanged() {
    assert!(
        app_root().join("pub/index.php").is_file(),
        "install apps/magento first"
    );
    let server = Server::start(18240);

    let (status, body) = server.get("/");
    assert_eq!(status, 200, "storefront: {}", title(&body));
    assert!(
        body.len() > 10_000,
        "a Magento page is not 10kB of anything: {} bytes",
        body.len()
    );
}

#[test]
#[ignore = "requires a Magento installation, MariaDB and OpenSearch"]
fn different_urls_return_different_pages() {
    assert!(
        app_root().join("pub/index.php").is_file(),
        "install apps/magento first"
    );
    // This is the property a naive worker mode breaks, and it breaks it
    // *silently*: Magento's request object is a shared instance in the object
    // manager built from the first request, so every later URL is served the
    // first URL's page with HTTP 200. Measured: the login page, the
    // account-creation page and a missing page all came back as the homepage,
    // byte for byte.
    //
    // A worker script CAN satisfy this — snapshotting `_sharedInstances` after
    // boot and restoring it per request passes all twelve rounds of the soak in
    // bench/magento-worker-spike.sh. It is not shipped because it leaks ~2 MB a
    // request; see docs/worker-mode.md. So this test still guards
    // `request-cycle`, and any future recipe has to pass it *and* hold memory
    // flat before it can be believed.
    let server = Server::start(18241);

    let (home_status, home) = server.get("/");
    let (login_status, login) = server.get("/customer/account/login/");
    let (missing_status, missing) = server.get("/no-such-page-xyz");
    let (home_again_status, home_again) = server.get("/");

    assert_eq!(home_status, 200, "home");
    assert_eq!(login_status, 200, "login");
    assert_eq!(
        missing_status, 404,
        "a missing page must be a 404, got {missing_status}"
    );
    assert_eq!(home_again_status, 200, "home again");

    assert_ne!(
        title(&home),
        title(&login),
        "the login page came back as the homepage — the request did not reach routing"
    );
    assert_ne!(
        title(&home),
        title(&missing),
        "a missing page came back as the homepage"
    );
    assert_eq!(
        title(&home),
        title(&home_again),
        "the homepage changed between two identical requests"
    );
}
