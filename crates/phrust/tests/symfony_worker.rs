//! Symfony under worker mode: the kernel is booted once and then shared by
//! every request that child serves.
//!
//! This is the model that asks something of the application, so these tests are
//! aimed at what it asks. Booting once is easy to demonstrate; the question
//! that matters is whether Symfony's own defences still hold when the container,
//! the firewall and the token storage are no longer rebuilt per request.
//!
//! Setup is in docs/testing-real-applications.md. The tests skip, rather than
//! fail, when the application is absent.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn app_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/symfony")
}

fn app_available() -> bool {
    if app_root().join("public/index.php").is_file() {
        return true;
    }
    eprintln!("skipping: apps/symfony is not installed — see docs/testing-real-applications.md");
    false
}

/// Installs the worker script the way a deployment would: into the app's
/// `public/`, from the fixture the documentation tells operators to copy.
fn install_worker(port: u16) -> PathBuf {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/fixtures/symfony/public/phrust-worker.php");
    // The setup script owns phrust-worker.php. The native framework suite
    // needs that file after these Rust tests have stopped their servers.
    let installed = app_root().join(format!(
        "public/phrust-test-{}-{port}.php",
        std::process::id()
    ));
    std::fs::copy(&source, &installed)
        .unwrap_or_else(|error| panic!("install {}: {error}", source.display()));
    installed
}

struct Server {
    child: std::process::Child,
    port: u16,
    jars: PathBuf,
    worker: PathBuf,
}

impl Server {
    fn start(port: u16, children: &str) -> Self {
        let jars = std::env::temp_dir().join(format!("phrust-worker-{port}"));
        std::fs::create_dir_all(&jars).expect("cookie jar directory");
        let worker = install_worker(port);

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

        let server = Self {
            child,
            port,
            jars,
            worker,
        };
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            if server.get_anonymous("/whoami").contains("area=WHOAMI") {
                return server;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("Symfony never became ready under worker mode");
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn jar(&self, user: &str) -> PathBuf {
        self.jars.join(format!("{user}.jar"))
    }

    fn get_anonymous(&self, path: &str) -> String {
        let output = std::process::Command::new("curl")
            .args(["-s", "--max-time", "30", &self.url(path)])
            .output()
            .expect("curl");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Returns (headers, body) for an anonymous GET.
    fn get_with_headers(&self, path: &str) -> (String, String) {
        let output = std::process::Command::new("curl")
            .args(["-s", "-D", "-", "--max-time", "30", &self.url(path)])
            .output()
            .expect("curl");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        match text.split_once("\r\n\r\n") {
            Some((headers, body)) => (headers.to_lowercase(), body.to_owned()),
            None => (text.to_lowercase(), String::new()),
        }
    }

    fn as_user(&self, user: &str, path: &str) -> (u16, String) {
        let jar = self.jar(user);
        let output = std::process::Command::new("curl")
            .args([
                "-s",
                "--max-time",
                "30",
                "-b",
                jar.to_str().expect("utf-8"),
                "-c",
                jar.to_str().expect("utf-8"),
                "-w",
                "\n%{http_code}",
                &self.url(path),
            ])
            .output()
            .expect("curl");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let (body, status) = text.rsplit_once('\n').unwrap_or(("", "0"));
        (status.trim().parse().unwrap_or(0), body.to_owned())
    }

    /// Logs a user in through the real form, failing loudly if the
    /// authenticator rejected them: a *failed* login is also a 302, back to the
    /// form, so the status alone proves nothing.
    fn log_in(&self, user: &str, password: &str) -> u16 {
        let jar = self.jar(user);
        let _ = std::process::Command::new("curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                "-c",
                jar.to_str().expect("utf-8"),
                &self.url("/login"),
            ])
            .output();
        let output = std::process::Command::new("curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                "-D",
                "-",
                "--max-time",
                "30",
                "-b",
                jar.to_str().expect("utf-8"),
                "-c",
                jar.to_str().expect("utf-8"),
                "-d",
                &format!("_username={user}&_password={password}"),
                &self.url("/login"),
            ])
            .output()
            .expect("curl");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            !text.to_lowercase().contains("location: http://127.0.0.1:")
                || !text.to_lowercase().contains("/login"),
            "{user} was rejected by the authenticator:\n{text}"
        );
        text.lines()
            .find_map(|line| line.strip_prefix("HTTP/1.1 "))
            .and_then(|line| line.split_whitespace().next())
            .and_then(|code| code.parse().ok())
            .unwrap_or(0)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
        std::fs::remove_dir_all(&self.jars).ok();
        std::fs::remove_file(&self.worker).ok();
    }
}

fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.split_whitespace()
        .find_map(|part| part.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key} in response: {body:?}"))
}

/// Reads a response header the worker script sets.
fn header<'a>(headers: &'a str, name: &str) -> &'a str {
    headers
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{}: ", name.to_lowercase())))
        .unwrap_or_else(|| panic!("no {name} header in:\n{headers}"))
        .trim()
}

#[test]
fn the_kernel_boots_once_and_serves_every_request() {
    if !app_available() {
        return;
    }
    // One child, so every request must land on the same booted kernel. The
    // boot id changes only when the application is built again; the counter is
    // how many requests that particular boot has served.
    let server = Server::start(18170, "1");

    let mut boots = HashSet::new();
    let mut counters = Vec::new();
    for _ in 0..12 {
        let (headers, body) = server.get_with_headers("/whoami");
        assert!(body.contains("area=WHOAMI"), "unexpected body: {body:?}");
        boots.insert(header(&headers, "X-Phrust-Boot").to_owned());
        counters.push(
            header(&headers, "X-Phrust-Requests")
                .parse::<u32>()
                .expect("request counter"),
        );
    }

    assert_eq!(
        boots.len(),
        1,
        "the kernel must be built once, not per request; saw {boots:?}"
    );
    // The readiness probe is served by the same worker, so the count starts
    // above 1; what matters is that it never restarts.
    for (step, seen) in counters.iter().enumerate() {
        assert_eq!(
            *seen,
            counters[0] + step as u32,
            "the counter must keep climbing within one boot, got {counters:?}"
        );
    }
}

#[test]
fn two_users_never_see_each_others_session_through_a_shared_kernel() {
    if !app_available() {
        return;
    }
    // The risk worker mode introduces: the firewall, the token storage and the
    // whole container are now shared between requests instead of rebuilt. If
    // any of them keeps the previous request's user, this is where it shows.
    let server = Server::start(18171, "2");

    assert_eq!(server.log_in("alice", "alice-secret"), 302, "alice login");
    assert_eq!(server.log_in("bob", "bob-secret"), 302, "bob login");

    let mut alice_sessions = HashSet::new();
    let mut bob_sessions = HashSet::new();

    for _ in 0..25 {
        let (status, body) = server.as_user("alice", "/whoami");
        assert_eq!(status, 200, "alice: {body:?}");
        assert_eq!(field(&body, "user"), "alice", "alice saw: {body:?}");
        alice_sessions.insert(field(&body, "session").to_owned());

        let (status, body) = server.as_user("bob", "/whoami");
        assert_eq!(status, 200, "bob: {body:?}");
        assert_eq!(field(&body, "user"), "bob", "bob saw: {body:?}");
        bob_sessions.insert(field(&body, "session").to_owned());
    }

    assert_eq!(alice_sessions.len(), 1, "alice's session id must be stable");
    assert_eq!(bob_sessions.len(), 1, "bob's session id must be stable");
    assert!(
        alice_sessions.is_disjoint(&bob_sessions),
        "the two users shared a session id: {alice_sessions:?} vs {bob_sessions:?}"
    );
}

#[test]
fn authorization_still_holds_when_the_firewall_is_never_rebuilt() {
    if !app_available() {
        return;
    }
    let server = Server::start(18172, "2");

    assert_eq!(server.log_in("alice", "alice-secret"), 302, "alice login");
    assert_eq!(server.log_in("bob", "bob-secret"), 302, "bob login");

    // Interleaved deliberately: an admin request immediately before a
    // non-admin one is what catches a token that outlived its request.
    for _ in 0..10 {
        let (admin_status, admin_body) = server.as_user("alice", "/admin");
        assert_eq!(admin_status, 200, "alice is ROLE_ADMIN: {admin_body:?}");

        let (denied_status, denied_body) = server.as_user("bob", "/admin");
        assert_eq!(
            denied_status, 403,
            "bob is not an admin, and a shared kernel must not change that: {denied_body:?}"
        );
    }

    let anonymous = server.get_anonymous("/admin");
    assert!(
        !anonymous.contains("area=ADMIN"),
        "anonymous reached the admin area: {anonymous:?}"
    );
}
