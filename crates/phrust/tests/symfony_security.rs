//! Session isolation and authorization, against a real Symfony application.
//!
//! Two users log in and then hammer the server concurrently. Every response
//! must belong to the user who asked for it — no session, identity or role may
//! ever cross between them, however the kernel happens to distribute requests
//! across forked workers.
//!
//! The application lives in `apps/symfony`, which is not committed. When it is
//! absent these tests skip rather than fail; `docs/testing-real-applications.md`
//! has the setup command.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn app_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/symfony")
}

/// Returns false and prints why when the application is not installed.
fn app_available() -> bool {
    if app_root().join("public/index.php").is_file() {
        return true;
    }
    eprintln!("skipping: apps/symfony is not installed — see docs/testing-real-applications.md");
    false
}

struct Server {
    child: std::process::Child,
    port: u16,
    jars: PathBuf,
}

impl Server {
    fn start(port: u16, requests_per_child: &str) -> Self {
        let jars = std::env::temp_dir().join(format!("phrust-sec-{port}"));
        std::fs::create_dir_all(&jars).expect("cookie jar directory");

        let child = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
            .args([
                "serve",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--docroot",
                app_root().join("public").to_str().expect("utf-8 path"),
                "--children",
                "4",
                "--requests-per-child",
                requests_per_child,
            ])
            .spawn()
            .expect("spawn phrust");

        let server = Self { child, port, jars };
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            if server.get_anonymous("/whoami").contains("area=WHOAMI") {
                return server;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("Symfony never became ready");
    }

    fn jar(&self, user: &str) -> PathBuf {
        self.jars.join(format!("{user}.jar"))
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn get_anonymous(&self, path: &str) -> String {
        let output = std::process::Command::new("curl")
            .args(["-s", "--max-time", "30", &self.url(path)])
            .output()
            .expect("curl");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A request carrying `user`'s cookie jar. Returns (status, body).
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

    /// Logs a user in through the real form. Returns the HTTP status.
    fn log_in(&self, user: &str, password: &str) -> u16 {
        let jar = self.jar(user);
        // Visit the form first, so the session exists before authentication —
        // which is what makes session fixation testable.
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
                "--max-time",
                "30",
                "-b",
                jar.to_str().expect("utf-8"),
                "-c",
                jar.to_str().expect("utf-8"),
                "-w",
                "%{http_code}",
                "-d",
                &format!("_username={user}&_password={password}"),
                &self.url("/login"),
            ])
            .output()
            .expect("curl");
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .unwrap_or(0)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
        std::fs::remove_dir_all(&self.jars).ok();
    }
}

/// Extracts `key=value` from the plain-text controller output.
fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.split_whitespace()
        .find_map(|part| part.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key} in response: {body:?}"))
}

#[test]
fn two_users_never_see_each_others_session_under_concurrency() {
    if !app_available() {
        return;
    }
    let server = Server::start(18160, "1");

    assert_eq!(
        server.log_in("alice", "alice-secret"),
        302,
        "alice could not log in"
    );
    assert_eq!(
        server.log_in("bob", "bob-secret"),
        302,
        "bob could not log in"
    );

    let alice_session = field(&server.as_user("alice", "/whoami").1, "session").to_owned();
    let bob_session = field(&server.as_user("bob", "/whoami").1, "session").to_owned();
    assert_ne!(alice_session, bob_session, "both users share one session");

    // Hammer it: both users at once, across all four workers.
    let (alice_seen, bob_seen, workers) = std::thread::scope(|scope| {
        let alice = scope.spawn(|| {
            (0..25)
                .map(|_| server.as_user("alice", "/whoami").1)
                .collect::<Vec<_>>()
        });
        let bob = scope.spawn(|| {
            (0..25)
                .map(|_| server.as_user("bob", "/whoami").1)
                .collect::<Vec<_>>()
        });
        let alice = alice.join().expect("alice thread");
        let bob = bob.join().expect("bob thread");
        let workers: HashSet<String> = alice
            .iter()
            .chain(bob.iter())
            .map(|body| field(body, "pid").to_owned())
            .collect();
        (alice, bob, workers)
    });

    for body in &alice_seen {
        assert_eq!(
            field(body, "user"),
            "alice",
            "alice was served someone else: {body:?}"
        );
        assert_eq!(
            field(body, "session"),
            alice_session,
            "alice's session changed: {body:?}"
        );
        assert_eq!(
            field(body, "roles"),
            "ROLE_ADMIN",
            "alice's roles changed: {body:?}"
        );
    }
    for body in &bob_seen {
        assert_eq!(
            field(body, "user"),
            "bob",
            "bob was served someone else: {body:?}"
        );
        assert_eq!(
            field(body, "session"),
            bob_session,
            "bob's session changed: {body:?}"
        );
        assert_eq!(
            field(body, "roles"),
            "ROLE_USER",
            "bob's roles changed: {body:?}"
        );
    }

    // If every request landed on one worker, this proves nothing about forking.
    assert!(
        workers.len() > 1,
        "all requests were served by one worker: {workers:?}"
    );
}

#[test]
fn authorization_is_enforced_for_each_identity() {
    if !app_available() {
        return;
    }
    let server = Server::start(18161, "1");
    server.log_in("alice", "alice-secret");
    server.log_in("bob", "bob-secret");

    let (admin_status, admin_body) = server.as_user("alice", "/admin");
    assert_eq!(
        admin_status, 200,
        "an administrator was refused the admin area"
    );
    assert_eq!(field(&admin_body, "user"), "alice");

    let (bob_status, _) = server.as_user("bob", "/admin");
    assert_eq!(
        bob_status, 403,
        "a non-administrator reached the admin area"
    );

    let (anon_status, _) = server.as_user("nobody", "/admin");
    assert_eq!(
        anon_status, 302,
        "an anonymous visitor was not sent to log in"
    );
}

#[test]
fn a_planted_session_id_does_not_survive_authentication() {
    if !app_available() {
        return;
    }
    // Session fixation. An attacker who can set a victim's session cookie
    // before they log in must not end up holding an authenticated session.
    // Symfony regenerates the id on login; this proves phrust does not defeat
    // that by serving the old session back from a warm worker.
    //
    // Note there is nothing to compare before login: Symfony issues no session
    // to an anonymous visitor at all, which is why the id is planted instead.
    let server = Server::start(18162, "1");
    const PLANTED: &str = "attackerchosensessionid0000000000";

    let jar = server.jars.join("victim.jar");
    let status = std::process::Command::new("curl")
        .args([
            "-s",
            "-o",
            "/dev/null",
            "--max-time",
            "30",
            "-H",
            &format!("Cookie: PHPSESSID={PLANTED}"),
            "-c",
            jar.to_str().expect("utf-8"),
            "-w",
            "%{http_code}",
            "-d",
            "_username=alice&_password=alice-secret",
            &server.url("/login"),
        ])
        .output()
        .expect("curl");
    assert_eq!(
        String::from_utf8_lossy(&status.stdout).trim(),
        "302",
        "the login itself failed, so this proves nothing about fixation"
    );

    // Netscape cookie-jar format. Comments start with "# ", but curl marks
    // HttpOnly cookies with a "#HttpOnly_" domain prefix — and Symfony's
    // session cookie is HttpOnly, so filtering every line beginning with '#'
    // discards exactly the cookie under test.
    let issued = std::fs::read_to_string(&jar)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.starts_with("# ") && !line.trim().is_empty())
        .filter_map(|line| line.split('\t').nth(6))
        .next_back()
        .unwrap_or_default()
        .to_owned();

    assert!(
        !issued.is_empty(),
        "no session cookie was issued on login, so the planted one may still be in use"
    );
    assert_ne!(
        issued, PLANTED,
        "the planted session id survived authentication - session fixation"
    );

    // And the planted id must be worthless.
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "30",
            "-H",
            &format!("Cookie: PHPSESSID={PLANTED}"),
            &server.url("/whoami"),
        ])
        .output()
        .expect("curl");
    let body = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(
        field(&body, "user"),
        "anonymous",
        "the planted session id was authenticated: {body:?}"
    );
}

#[test]
fn logging_out_ends_the_session() {
    if !app_available() {
        return;
    }
    let server = Server::start(18163, "1");
    assert_eq!(server.log_in("alice", "alice-secret"), 302);
    assert_eq!(
        field(&server.as_user("alice", "/whoami").1, "user"),
        "alice"
    );

    let _ = server.as_user("alice", "/logout");

    assert_eq!(
        field(&server.as_user("alice", "/whoami").1, "user"),
        "anonymous",
        "the user was still authenticated after logging out"
    );
    assert_eq!(
        server.as_user("alice", "/admin").0,
        302,
        "the admin area was still reachable after logging out"
    );
}

#[test]
fn reusing_children_warns_because_front_controllers_are_not_re_executable() {
    // Symfony's public/index.php does `require_once autoload_runtime.php`, and
    // that file is what runs the kernel. Executed a second time in the same
    // child the require_once is a no-op, nothing runs, and the client gets an
    // empty 200 — a silent failure, which is worse than a loud one.
    //
    // This is a fork-per-request hazard specifically. Under request-cycle PHP's
    // request shutdown resets `included_files`, so require_once re-arms and the
    // second execution runs normally — proven by
    // request_cycle_serves_a_declaring_script_repeatedly. Worker mode is the
    // real answer for a front controller; this warning is for operators who
    // reuse forked children instead.
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            "127.0.0.1:18164",
            "--handler",
            &format!(
                "{}/../../fixtures/warm/handler.php",
                env!("CARGO_MANIFEST_DIR")
            ),
            "--children",
            "1",
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "0",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn phrust");

    std::thread::sleep(Duration::from_secs(2));
    server.kill().ok();
    server.wait().ok();

    let mut stderr = String::new();
    if let Some(pipe) = server.stderr.as_mut() {
        use std::io::Read;
        let _ = pipe.read_to_string(&mut stderr);
    }

    assert!(
        stderr.contains("require_once") && stderr.contains("--requests-per-child 1"),
        "reusing children must warn about non-re-executable entry scripts:\n{stderr}"
    );
}
