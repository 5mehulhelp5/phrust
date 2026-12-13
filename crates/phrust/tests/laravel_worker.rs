//! Laravel under worker mode: the application container is booted once and
//! shared by every request that child serves.
//!
//! Laravel's container caches the first request it resolved, along with
//! everything built from it — the session, the authenticated user, the request
//! itself. Under php-fpm that is harmless because the process dies. Here it is
//! the whole risk, and it is what these tests are pointed at.
//!
//! Setup is in docs/testing-real-applications.md. The tests skip, rather than
//! fail, when the application is absent.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn app_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/laravel")
}

fn fixture(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/fixtures/laravel")
        .join(relative)
}

fn app_available() -> bool {
    if app_root().join("artisan").is_file() {
        return true;
    }
    eprintln!("skipping: apps/laravel is not installed — see docs/testing-real-applications.md");
    false
}

/// Installs the worker script and the fixture routes, as a deployment would.
fn install() -> PathBuf {
    for relative in ["public/phrust-worker.php", "routes/web.php"] {
        let source = fixture(relative);
        let target = app_root().join(relative);
        std::fs::copy(&source, &target)
            .unwrap_or_else(|error| panic!("install {}: {error}", source.display()));
    }
    app_root().join("public/phrust-worker.php")
}

struct Server {
    child: std::process::Child,
    port: u16,
    jars: PathBuf,
}

impl Server {
    fn start(port: u16, children: &str) -> Self {
        let jars = std::env::temp_dir().join(format!("phrust-laravel-{port}"));
        std::fs::create_dir_all(&jars).expect("cookie jar directory");
        let worker = install();

        let child = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
            .args([
                "serve",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--docroot",
                app_root().join("public").to_str().expect("utf-8 path"),
                "--worker",
                worker.to_str().expect("utf-8 path"),
                "--mode",
                "worker",
                "--children",
                children,
            ])
            .spawn()
            .expect("spawn phrust");

        let server = Self { child, port, jars };
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            if server.get("anon", "/whoami").1.contains("user=") {
                return server;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("Laravel never became ready under worker mode");
    }

    fn jar(&self, user: &str) -> PathBuf {
        self.jars.join(format!("{user}.jar"))
    }

    /// A request carrying `user`'s cookie jar. Returns (headers, body).
    fn get(&self, user: &str, path: &str) -> (String, String) {
        let jar = self.jar(user);
        let output = std::process::Command::new("curl")
            .args([
                "-s",
                "-D",
                "-",
                "--max-time",
                "30",
                "-b",
                jar.to_str().expect("utf-8"),
                "-c",
                jar.to_str().expect("utf-8"),
                &format!("http://127.0.0.1:{}{path}", self.port),
            ])
            .output()
            .expect("curl");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        match text.split_once("\r\n\r\n") {
            Some((headers, body)) => (headers.to_lowercase(), body.to_owned()),
            None => (text.to_lowercase(), String::new()),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
        std::fs::remove_dir_all(&self.jars).ok();
    }
}

fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.split_whitespace()
        .find_map(|part| part.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key} in response: {body:?}"))
}

fn header<'a>(headers: &'a str, name: &str) -> &'a str {
    headers
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{}: ", name.to_lowercase())))
        .unwrap_or_else(|| panic!("no {name} header in:\n{headers}"))
        .trim()
}

#[test]
fn the_container_is_booted_once_and_serves_every_request() {
    if !app_available() {
        return;
    }
    let server = Server::start(18180, "1");

    let mut boots = HashSet::new();
    for _ in 0..12 {
        let (headers, body) = server.get("anon", "/whoami");
        assert!(body.contains("user="), "unexpected body: {body:?}");
        boots.insert(header(&headers, "X-Phrust-Boot").to_owned());
    }

    assert_eq!(
        boots.len(),
        1,
        "the container must be built once, not per request; saw {boots:?}"
    );
}

#[test]
fn two_users_never_see_each_others_session_through_a_shared_container() {
    if !app_available() {
        return;
    }
    // The specific failure this exists to catch: Laravel's container caches the
    // first request it resolved. If the worker script's resets are wrong, the
    // second user is served the first user's session — silently, with a 200.
    let server = Server::start(18181, "2");

    assert!(
        server
            .get("alice", "/login/alice")
            .1
            .contains("logged-in=alice")
    );
    assert!(server.get("bob", "/login/bob").1.contains("logged-in=bob"));

    let mut alice_sessions = HashSet::new();
    let mut bob_sessions = HashSet::new();

    for _ in 0..25 {
        let (_, body) = server.get("alice", "/whoami");
        assert_eq!(field(&body, "user"), "alice", "alice saw: {body:?}");
        alice_sessions.insert(field(&body, "session").to_owned());

        let (_, body) = server.get("bob", "/whoami");
        assert_eq!(field(&body, "user"), "bob", "bob saw: {body:?}");
        bob_sessions.insert(field(&body, "session").to_owned());
    }

    assert_eq!(alice_sessions.len(), 1, "alice's session id must be stable");
    assert_eq!(bob_sessions.len(), 1, "bob's session id must be stable");
    assert!(
        alice_sessions.is_disjoint(&bob_sessions),
        "the two users shared a session: {alice_sessions:?} vs {bob_sessions:?}"
    );
}

#[test]
fn logging_out_does_not_strand_the_session_in_the_container() {
    if !app_available() {
        return;
    }
    let server = Server::start(18182, "1");

    assert!(
        server
            .get("carol", "/login/carol")
            .1
            .contains("logged-in=carol")
    );
    assert_eq!(field(&server.get("carol", "/whoami").1, "user"), "carol");

    server.get("carol", "/logout");
    let (_, body) = server.get("carol", "/whoami");
    assert_eq!(
        field(&body, "user"),
        "anonymous",
        "the invalidated session survived in a shared container: {body:?}"
    );
}
