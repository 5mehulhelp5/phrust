//! The isolation models, and what each one actually guarantees.
//!
//! `request-cycle` keeps the process and tears down the request — php-fpm's
//! model, which any application tolerates. `worker` keeps both: the application
//! boots once and drives the loop itself, which is the only model that avoids
//! rebuilding it per request.

use std::collections::HashSet;
use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn get(port: u16) -> (u16, String) {
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "20",
            "-w",
            "\n%{http_code}",
            &format!("http://127.0.0.1:{port}/"),
        ])
        .output()
        .expect("curl");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", "0"));
    (status.trim().parse().unwrap_or(0), body.to_owned())
}

fn start(port: u16, mode: &str) -> std::process::Child {
    let server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker/state.php"),
            "--children",
            "2",
            "--mode",
            mode,
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }
    server
}

fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.split_whitespace()
        .find_map(|part| part.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key} in {body:?}"))
}

#[test]
fn request_cycle_serves_a_declaring_script_repeatedly() {
    // Under fork-per-request this file is fine only because each child runs it
    // once. On a persistent child it is re-executed, and without a request cycle
    // PHP would refuse: "Cannot redeclare phrust_worker_helper()".
    let port = 18170;
    let mut server = start(port, "request-cycle");

    let responses: Vec<(u16, String)> = (0..30).map(|_| get(port)).collect();
    let pids: HashSet<&str> = responses.iter().map(|(_, b)| field(b, "pid")).collect();

    server.kill().ok();
    server.wait().ok();

    for (status, body) in &responses {
        assert_eq!(
            *status, 200,
            "a request failed on a persistent child: {body:?}"
        );
        assert_eq!(
            field(body, "fn"),
            "ok",
            "the declared function was unusable"
        );
        assert_eq!(
            field(body, "class"),
            "declared",
            "the declared class was unusable"
        );
    }

    // The point of worker mode: the processes stay.
    assert!(
        pids.len() <= 3,
        "children are not persisting: {} distinct pids over 30 requests",
        pids.len()
    );
}

#[test]
fn request_cycle_lets_no_state_survive_a_request() {
    // The other half of the contract. The process persists; nothing it did does.
    let port = 18171;
    let mut server = start(port, "request-cycle");

    let responses: Vec<(u16, String)> = (0..30).map(|_| get(port)).collect();

    server.kill().ok();
    server.wait().ok();

    let leaked: Vec<&String> = responses
        .iter()
        .map(|(_, body)| body)
        .filter(|body| field(body, "state") == "LEAKED")
        .collect();

    assert!(
        leaked.is_empty(),
        "{} of 30 requests saw a previous request's globals: {:?}",
        leaked.len(),
        leaked.first()
    );
}

#[test]
fn fork_per_request_still_works_and_still_forks() {
    // The other model remains available and behaves as documented: a fresh
    // process per request, so a declaring script is also fine — for the
    // opposite reason.
    let port = 18172;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker/state.php"),
            "--children",
            "2",
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "1",
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }

    let responses: Vec<(u16, String)> = (0..20).map(|_| get(port)).collect();
    let pids: HashSet<&str> = responses.iter().map(|(_, b)| field(b, "pid")).collect();

    server.kill().ok();
    server.wait().ok();

    for (status, body) in &responses {
        assert_eq!(*status, 200, "fork-per-request failed: {body:?}");
        assert_eq!(field(body, "state"), "fresh");
    }
    assert!(
        pids.len() > 3,
        "fork-per-request should use a new process each time, saw {} pids",
        pids.len()
    );
}

// ── worker mode: the application stays booted ───────────────────────────────

/// GETs one path, returning (status, body).
fn get_path(port: u16, path: &str) -> (u16, String) {
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "20",
            "-w",
            "\n%{http_code}",
            &format!("http://127.0.0.1:{port}{path}"),
        ])
        .output()
        .expect("curl");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", "0"));
    (status.trim().parse().unwrap_or(0), body.to_owned())
}

fn worker_field<'a>(body: &'a str, key: &str) -> &'a str {
    body.split_whitespace()
        .find_map(|part| part.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key} in {body:?}"))
}

#[test]
fn worker_mode_boots_the_application_once_per_child() {
    // The property that distinguishes a worker from php-fpm: the bootstrap
    // happens once per child, not once per request. An earlier version of this
    // code reused the process but re-ran the script, which looks correct if you
    // only check that pids repeat — so the boot id and the counter are what
    // this asserts on.
    const CHILDREN: usize = 2;
    let port = 18180;

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker-loop/worker.php"),
            "--worker",
            &workspace("fixtures/worker-loop/worker.php"),
            "--mode",
            "worker",
            "--children",
            &CHILDREN.to_string(),
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(100));
    }

    let responses: Vec<(u16, String)> = (0..24).map(|_| get(port)).collect();

    server.kill().ok();
    server.wait().ok();

    for (status, body) in &responses {
        assert_eq!(*status, 200, "worker mode failed a request: {body:?}");
    }

    let boots: HashSet<&str> = responses
        .iter()
        .map(|(_, body)| worker_field(body, "boot_id"))
        .collect();
    assert_eq!(
        boots.len(),
        CHILDREN,
        "the application booted {} times over 24 requests; it must boot once per \
         child. Boot ids: {boots:?}",
        boots.len()
    );

    // Per-child state must accumulate, which only happens if nothing resets it.
    let highest: u32 = responses
        .iter()
        .map(|(_, body)| worker_field(body, "served").parse().unwrap_or(0))
        .max()
        .unwrap_or(0);
    assert!(
        highest > 1,
        "no child served more than one request, so the loop is not looping"
    );
}

#[test]
fn worker_mode_without_a_worker_script_says_so() {
    let port = 18181;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker/state.php"),
            "--mode",
            "worker",
            "--children",
            "1",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut exited = None;
    while Instant::now() < deadline {
        if let Some(status) = server.try_wait().expect("try_wait") {
            exited = Some(status);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    // Kill BEFORE reading. `read_to_string` waits for EOF, and a process that
    // is still running never sends one — so if this refusal ever regressed,
    // reading first would hang the suite instead of failing it.
    server.kill().ok();
    server.wait().ok();
    let mut stderr = String::new();
    if let Some(pipe) = server.stderr.as_mut() {
        use std::io::Read;
        let _ = pipe.read_to_string(&mut stderr);
    }

    assert!(
        exited.is_some(),
        "worker mode without a script must not start serving"
    );
    assert!(
        stderr.contains("worker script"),
        "the error must say what is missing:\n{stderr}"
    );
}

// ── how a request ends ──────────────────────────────────────────────────────

/// Starts a worker whose handler can be told how to end each request.
fn start_exit_worker(port: u16) -> std::process::Child {
    let script = workspace("fixtures/worker-exit/worker.php");
    let server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &script,
            "--worker",
            &script,
            "--mode",
            "worker",
            "--children",
            "1",
        ])
        .spawn()
        .expect("spawn phrust");

    let mut server = server;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        if fetch(port, "/?end=return").contains("boot=") {
            return server;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // Kill before panicking: a survivor holds the port and this binary's
    // stdout, which hangs the whole test target rather than failing it.
    server.kill().ok();
    server.wait().ok();
    panic!("worker on port {port} never became ready");
}

fn fetch(port: u16, path: &str) -> String {
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "20",
            &format!("http://127.0.0.1:{port}{path}"),
        ])
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn boot_of(body: &str) -> String {
    body.split_whitespace()
        .find_map(|part| part.strip_prefix("boot="))
        .unwrap_or_else(|| panic!("no boot id in: {body:?}"))
        .to_owned()
}

#[test]
fn exit_in_a_handler_ends_the_request_not_the_worker() {
    // exit() is ordinary PHP, not an error: wp_redirect(), wp_die() and
    // Symfony's Runtime all end a good response with it. PHP 8 implements it as
    // an unwind-exit sentinel that propagates like an exception, so left
    // uncleared it unwinds the worker's own loop — and because the response had
    // already been sent, the only visible symptom was the application quietly
    // booting again on every request.
    let port = 18186;
    let mut server = start_exit_worker(port);

    let first = boot_of(&fetch(port, "/?end=return"));
    let through_exit = boot_of(&fetch(port, "/?end=exit"));
    let after = boot_of(&fetch(port, "/?end=return"));

    server.kill().ok();
    server.wait().ok();

    assert_eq!(through_exit, first, "exit() rebooted the application");
    assert_eq!(after, first, "the worker did not survive exit()");
}

#[test]
fn an_uncaught_exception_discards_partial_output_and_retires_the_worker() {
    let port = 18187;
    let mut server = start_exit_worker(port);

    let first = boot_of(&fetch(port, "/?end=return"));
    let (status, body) = get_path(port, "/?end=throw");
    let after = boot_of(&fetch(port, "/?end=return"));

    server.kill().ok();
    server.wait().ok();

    assert_eq!(status, 500);
    assert_eq!(body, "Internal Server Error");
    assert_ne!(first, after);
}

#[test]
fn a_missing_worker_script_names_the_file() {
    // This was reported as "worker socket: No such file or directory" — an
    // error about the wrong subsystem, naming no file. Every path the zygote
    // resolves went through the same io::Error conversion.
    let port = 18188;
    let missing = workspace("fixtures/worker/definitely-not-here.php");
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker/state.php"),
            "--worker",
            &missing,
            "--mode",
            "worker",
            "--children",
            "1",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut exited = None;
    while Instant::now() < deadline {
        if let Some(status) = server.try_wait().expect("try_wait") {
            exited = Some(status);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if exited.is_none() {
        server.kill().ok();
        server.wait().ok();
        panic!("a missing worker script must stop the server");
    }

    let mut stderr = String::new();
    if let Some(pipe) = server.stderr.as_mut() {
        use std::io::Read;
        let _ = pipe.read_to_string(&mut stderr);
    }

    server.wait().ok();

    assert!(
        stderr.contains("worker script"),
        "the error must say what it was resolving:\n{stderr}"
    );
    assert!(
        stderr.contains("definitely-not-here.php"),
        "the error must name the file:\n{stderr}"
    );
    assert!(
        !stderr.contains("worker socket"),
        "a missing file is not a socket error:\n{stderr}"
    );
}

// ── children serving their own socket ───────────────────────────────────────

/// Starts a worker pool where each child binds the listening address itself.
fn start_direct(port: u16, children: &str) -> std::process::Child {
    let docroot = workspace("fixtures/direct");
    let server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--docroot",
            &docroot,
            "--worker",
            &workspace("fixtures/direct/worker.php"),
            "--mode",
            "worker",
            "--direct",
            "true",
            "--children",
            children,
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        if fetch(port, "/index.php").contains("boot=") {
            return server;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let mut server = server;
    server.kill().ok();
    server.wait().ok();
    panic!("direct worker on port {port} never became ready");
}

#[test]
fn every_child_binds_the_same_address_and_serves() {
    // SO_REUSEPORT is the whole mechanism: without it the second child to bind
    // gets EADDRINUSE and the pool is one child pretending to be four.
    let port = 18189;
    let mut server = start_direct(port, "4");

    let mut pids = HashSet::new();
    let mut boots = HashSet::new();
    for _ in 0..40 {
        let body = fetch(port, "/index.php");
        assert!(body.contains("boot="), "unexpected body: {body:?}");
        pids.insert(
            body.split_whitespace()
                .find_map(|part| part.strip_prefix("pid="))
                .expect("pid")
                .to_owned(),
        );
        boots.insert(boot_of(&body));
    }

    server.kill().ok();
    server.wait().ok();

    assert!(
        pids.len() > 1,
        "every request landed on one child, so the address was not shared: {pids:?}"
    );
    assert!(
        boots.len() <= 4,
        "each child boots the application once, so at most one id per child: {boots:?}"
    );
}

#[test]
fn a_self_serving_child_serves_static_files_without_php() {
    // The master used to do this. If a child cannot, turning direct mode on
    // would quietly start routing every asset through the application.
    let port = 18190;
    let mut server = start_direct(port, "2");

    let css = fetch(port, "/style.css");
    let headers = {
        let output = std::process::Command::new("curl")
            .args([
                "-s",
                "-D",
                "-",
                "-o",
                "/dev/null",
                "--max-time",
                "20",
                &format!("http://127.0.0.1:{port}/style.css"),
            ])
            .output()
            .expect("curl");
        String::from_utf8_lossy(&output.stdout).to_lowercase()
    };
    // A path with no file behind it falls through to the front controller —
    // that is what makes framework routing work, and the master does the same.
    // Direct mode has to apply identical rules or turning it on changes which
    // requests reach the application.
    let missing = fetch(port, "/no-such-file.txt");

    server.kill().ok();
    server.wait().ok();

    assert!(
        css.contains("rebeccapurple"),
        "static file not served: {css:?}"
    );
    assert!(
        headers.contains("content-type: text/css"),
        "a stylesheet must not be served as something else:\n{headers}"
    );
    assert!(
        missing.contains("boot="),
        "a missing path must reach the front controller, as it does through the \
         master: {missing:?}"
    );
}

#[test]
fn a_direct_worker_with_a_fixed_handler_answers_a_closing_client() {
    // `--handler` with no document root means nothing is resolved per request,
    // so the "answered without PHP" arm is *every* request rather than an
    // unusual one — and it dropped the connection before PHP ran whenever the
    // client asked to close. PHP still ran to completion, side effects and all,
    // and the response went nowhere: a bare EOF, only for `Connection: close`
    // and HTTP/1.0 clients, so it presented as intermittent.
    let port = 18194;
    let worker = workspace("fixtures/direct/worker.php");
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &worker,
            "--worker",
            &worker,
            "--mode",
            "worker",
            "--direct",
            "true",
            "--children",
            "1",
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }

    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "20",
            "-H",
            "Connection: close",
            &format!("http://127.0.0.1:{port}/"),
        ])
        .output()
        .expect("curl");
    let body = String::from_utf8_lossy(&output.stdout).into_owned();

    server.kill().ok();
    server.wait().ok();

    assert!(
        body.contains("boot="),
        "a client that asked to close got no response, though PHP ran: {body:?}"
    );
}

#[test]
fn direct_mode_keeps_a_connection_alive_across_requests() {
    // Without keep-alive every request would pay a fresh TCP handshake, which
    // is most of what direct mode set out to save.
    let port = 18191;
    let mut server = start_direct(port, "1");

    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "20",
            &format!("http://127.0.0.1:{port}/index.php"),
            &format!("http://127.0.0.1:{port}/index.php"),
            &format!("http://127.0.0.1:{port}/index.php"),
        ])
        .output()
        .expect("curl");
    let body = String::from_utf8_lossy(&output.stdout).into_owned();

    server.kill().ok();
    server.wait().ok();

    let counters: Vec<&str> = body
        .split_whitespace()
        .filter_map(|part| part.strip_prefix("served="))
        .collect();
    // The readiness probe already used this child, so the run does not start at
    // one. What matters is that all three were served by the same booted worker,
    // consecutively, without a reconnect resetting anything.
    let numbers: Vec<u32> = counters
        .iter()
        .map(|c| c.parse().expect("counter"))
        .collect();
    assert_eq!(numbers.len(), 3, "three responses expected: {body:?}");
    assert_eq!(
        numbers[1],
        numbers[0] + 1,
        "requests on one connection must be consecutive: {body:?}"
    );
    assert_eq!(
        numbers[2],
        numbers[1] + 1,
        "requests on one connection must be consecutive: {body:?}"
    );
}

#[test]
fn direct_mode_gives_php_the_peer_address_and_the_post_body() {
    // Two things the hardened parser must carry through to the application:
    // REMOTE_ADDR (used for rate limiting and logging) and a POST body. The
    // fixture echoes both.
    let port = 18192;
    let mut server = start_direct(port, "1");

    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "20",
            "-d",
            "name=value&x=1",
            &format!("http://127.0.0.1:{port}/index.php"),
        ])
        .output()
        .expect("curl");
    let body = String::from_utf8_lossy(&output.stdout).into_owned();

    server.kill().ok();
    server.wait().ok();

    let remote = body
        .split_whitespace()
        .find_map(|part| part.strip_prefix("remote="))
        .unwrap_or("MISSING");
    assert_eq!(
        remote, "127.0.0.1",
        "REMOTE_ADDR was not carried through: {body:?}"
    );

    let len = body
        .split_whitespace()
        .find_map(|part| part.strip_prefix("len="))
        .unwrap_or("MISSING");
    assert_eq!(
        len, "14",
        "the POST body was not delivered intact: {body:?}"
    );
}

#[test]
fn direct_mode_rejects_an_oversized_body_without_dying() {
    // A fictional Content-Length must be refused, and — the point — the child
    // must still serve the next request. A crash here would be a one-request
    // denial of service.
    let port = 18193;
    let mut server = start_direct(port, "1");

    let refused = std::process::Command::new("curl")
        .args([
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "20",
            "-H",
            "Content-Length: 999999999999",
            "-X",
            "POST",
            "--data-binary",
            "x",
            &format!("http://127.0.0.1:{port}/index.php"),
        ])
        .output()
        .expect("curl");
    let code = String::from_utf8_lossy(&refused.stdout).trim().to_owned();

    // The child is still alive and serving.
    let after = fetch(port, "/index.php");

    server.kill().ok();
    server.wait().ok();

    assert_eq!(
        code, "413",
        "an oversized body must be refused with 413, got {code}"
    );
    assert!(
        after.contains("boot="),
        "the child died on a hostile request instead of refusing it: {after:?}"
    );
}

/// Starts a server running `script` as an ordinary handler in `mode`.
fn start_handler(port: u16, mode: &str, script: &str) -> std::process::Child {
    let server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace(script),
            "--children",
            "1",
            "--mode",
            mode,
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 == 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    server
}

#[test]
fn a_worker_script_run_outside_worker_mode_says_so() {
    // The failure this prevents is silent. phrust_handle_request() is
    // registered in every mode, so a worker script pointed at request-cycle
    // used to have its loop condition come back false on the first call: the
    // body never ran, the script fell off the end, and the client got a blank
    // 200. Nothing in the log, nothing in the response, and an operator with a
    // worker script and a misconfigured mode had no thread to pull.
    //
    // FrankenPHP throws in the same situation. So does phrust now.
    let port = 18272;
    let mut server = start_handler(port, "request-cycle", "fixtures/worker-loop/worker.php");
    let (status, body) = get(port);
    server.kill().ok();
    server.wait().ok();

    assert_eq!(
        status, 500,
        "expected an error, got {status} with body {body:?}"
    );
    assert_eq!(body, "Internal Server Error");
}

#[test]
fn a_worker_script_in_worker_mode_is_told_it_is_a_worker() {
    // The marker a resident application refuses to boot without.
    let port = 18273;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker-loop/marker.php"),
            "--worker",
            &workspace("fixtures/worker-loop/marker.php"),
            "--children",
            "1",
            "--mode",
            "worker",
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }
    let (status, body) = get(port);
    server.kill().ok();
    server.wait().ok();

    assert_eq!(status, 200, "body {body:?}");
    assert!(
        body.contains("PHRUST_WORKER=1"),
        "a worker must be able to see that it is one; got {body:?}"
    );
}

#[test]
fn the_worker_marker_is_set_before_the_loop_starts() {
    // A resident application checks the marker at BOOT and refuses otherwise.
    // Setting it only per request is not enough: the guard runs before the
    // first request exists, sees nothing, and returns. The child then exits
    // immediately, the zygote respawns it forever, and every request hangs with
    // no error logged anywhere — which is exactly how this presented when an
    // unmodified mcube worker was first pointed at phrust.
    let port = 18274;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker-loop/boot-guard.php"),
            "--worker",
            &workspace("fixtures/worker-loop/boot-guard.php"),
            "--children",
            "1",
            "--mode",
            "worker",
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(100));
    }
    let (status, body) = get(port);
    server.kill().ok();
    server.wait().ok();

    assert_eq!(status, 200, "the boot guard refused; body {body:?}");
    assert!(body.contains("booted=ok"), "got {body:?}");
}

#[test]
fn prebooting_shares_one_booted_application_across_every_child() {
    // Worker mode without this boots the application once *per child*: four
    // workers mean four independent copies of the container, and a recycled
    // child pays the whole bootstrap again. That is what a threaded server has
    // to do, and it is not what a forking one has to do.
    //
    // With --preboot the zygote runs the worker script itself, up to the point
    // where it first asks for a request, and forks there. Every child resumes
    // inside that call with the application already built and shared
    // copy-on-write.
    //
    // The observable difference is the boot id: computed once, above the loop,
    // it is now identical in every child rather than distinct per child.
    const CHILDREN: usize = 4;
    let port = 18276;

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker-loop/worker.php"),
            "--worker",
            &workspace("fixtures/worker-loop/worker.php"),
            "--mode",
            "worker",
            "--preboot",
            "true",
            "--children",
            &CHILDREN.to_string(),
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(100));
    }
    let responses: Vec<(u16, String)> = (0..32).map(|_| get(port)).collect();
    server.kill().ok();
    server.wait().ok();

    for (status, body) in &responses {
        assert_eq!(*status, 200, "body {body:?}");
    }

    let boots: std::collections::HashSet<&str> = responses
        .iter()
        .map(|(_, body)| worker_field(body, "boot_id"))
        .collect();
    let pids: std::collections::HashSet<&str> = responses
        .iter()
        .map(|(_, body)| worker_field(body, "pid"))
        .collect();

    assert_eq!(
        boots.len(),
        1,
        "every child must serve from the zygote's single boot, saw {boots:?}"
    );
    assert!(
        pids.len() > 1,
        "the requests have to be spread over several children for this to mean \
         anything, saw {pids:?}"
    );
}

#[test]
fn prebooting_refuses_a_worker_script_that_opened_a_socket() {
    // Pre-booting subjects a worker script to the boot script's rule: a socket
    // opened above the loop is opened once in the zygote and inherited by every
    // child, so several processes write into one connection and interleave
    // their bytes. The symptom looks like a database fault, not a server one,
    // which is why this refuses to start rather than warning.
    let port = 18277;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker-loop/socket-at-boot.php"),
            "--worker",
            &workspace("fixtures/worker-loop/socket-at-boot.php"),
            "--mode",
            "worker",
            "--preboot",
            "true",
            "--children",
            "2",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut exited = None;
    while Instant::now() < deadline {
        if let Some(status) = server.try_wait().expect("try_wait") {
            exited = Some(status);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    // Kill first: see the note in the test above.
    server.kill().ok();
    server.wait().ok();
    let mut stderr = String::new();
    if let Some(pipe) = server.stderr.as_mut() {
        use std::io::Read;
        let _ = pipe.read_to_string(&mut stderr);
    }

    assert!(
        exited.is_some(),
        "a pre-booted worker that opened a socket must not start serving:\n{stderr}"
    );
    assert!(
        stderr.contains("socket"),
        "the refusal must name what it found:\n{stderr}"
    );
}

#[test]
fn a_fallback_script_runs_outside_the_resident_worker() {
    // Magento generates missing assets by handing the path to static.php. That
    // is developer-mode work: it must not run inside a worker holding a booted
    // application, which is why mcube's own FrankenPHP config routes it to
    // classic mode deliberately.
    //
    // phrust could not express that — isolation was a property of the whole
    // pool — so a missing asset reached the resident worker and got whatever
    // the worker script decided to say. With a fallback pool the master sends
    // it to request-cycle children instead, and the proof is that it comes back
    // from a different process than the one serving the front controller.
    let port = 18278;

    // Through a config file, because routing fallbacks are only expressible
    // there — which is also the route an operator takes.
    let config_path = std::env::temp_dir().join(format!("phrust-mixed-{port}.toml"));
    std::fs::write(
        &config_path,
        format!(
            r#"
[server]
listen = "127.0.0.1:{port}"

[php]
docroot = "{docroot}"
index   = "index.php"
worker  = "{worker}"

[[routing.fallback]]
prefix = "/static/"
script = "static.php"
query  = "resource"

[pool]
mode              = "worker"
children          = 1
fallback_children = 1
"#,
            docroot = workspace("fixtures/mixed/pub"),
            worker = workspace("fixtures/mixed/worker.php"),
        ),
    )
    .expect("write config");

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args(["serve", "--config", config_path.to_str().expect("utf-8")])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(100));
    }

    let (home_status, home) = get(port);
    let (asset_status, asset) = get_path(port, "/static/missing.css");
    server.kill().ok();
    server.wait().ok();

    assert_eq!(home_status, 200, "home: {home:?}");
    assert_eq!(asset_status, 200, "asset: {asset:?}");

    assert_eq!(
        worker_field(&home, "who"),
        "worker",
        "home came from {home:?}"
    );
    assert_eq!(
        worker_field(&asset, "who"),
        "fallback",
        "a missing asset must reach the fallback script, got {asset:?}"
    );
    assert_ne!(
        worker_field(&home, "pid"),
        worker_field(&asset, "pid"),
        "the fallback must run in its own process, not inside the resident \
         worker: home {home:?} asset {asset:?}"
    );
}

#[test]
fn a_route_prefix_can_have_its_own_worker_pool() {
    // Magento binds an area for the life of a worker process, so a deployment
    // needs one per area: storefront, REST, admin. FrankenPHP keys a worker by
    // its script filename and takes several; phrust took one, so a full store
    // needed three phrust processes and gave back the single-binary advantage
    // that is the whole argument for running it.
    //
    // A route pool is the same machinery the fallback pool uses, pointed at a
    // worker rather than at request-cycle children — including the environment,
    // because that is how an application is told which area it is serving.
    let port = 18279;
    let config_path = std::env::temp_dir().join(format!("phrust-routes-{port}.toml"));
    std::fs::write(
        &config_path,
        format!(
            r#"
[server]
listen = "127.0.0.1:{port}"

[php]
docroot = "{docroot}"
index   = "index.php"
worker  = "{worker}"

[pool]
mode     = "worker"
children = 1

[[pool.route]]
prefix   = "/rest/"
worker   = "{webapi}"
children = 1
env      = {{ PHRUST_TEST_AREA = "webapi_rest" }}
"#,
            docroot = workspace("fixtures/mixed/pub"),
            worker = workspace("fixtures/mixed/worker.php"),
            webapi = workspace("fixtures/mixed/webapi.php"),
        ),
    )
    .expect("write config");

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args(["serve", "--config", config_path.to_str().expect("utf-8")])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(100));
    }

    let (home_status, home) = get(port);
    let (rest_status, rest) = get_path(port, "/rest/V1/store/storeViews");
    server.kill().ok();
    server.wait().ok();

    assert_eq!(home_status, 200, "home: {home:?}");
    assert_eq!(rest_status, 200, "rest: {rest:?}");

    assert_eq!(worker_field(&home, "who"), "worker", "home: {home:?}");
    assert_eq!(
        worker_field(&rest, "who"),
        "webapi",
        "/rest/ must reach its own worker, got {rest:?}"
    );
    assert_eq!(
        worker_field(&rest, "area"),
        "webapi_rest",
        "a route pool must carry its own environment, got {rest:?}"
    );
    assert_ne!(
        worker_field(&home, "pid"),
        worker_field(&rest, "pid"),
        "the two areas must be separate processes: {home:?} / {rest:?}"
    );
}

#[test]
fn the_status_listener_reports_saturation_and_health() {
    // You cannot operate a resident server whose queue depth is invisible. When
    // every child is busy, a request waits — and from inside PHP that wait is
    // over by the time anything runs, so the application cannot see it either.
    // The server is the only thing that can report it.
    //
    // On its own listener rather than a path: an application owns its URL space,
    // and filtering a status path by source IP is how a balancer's health check
    // starts 404ing and takes every upstream out at once.
    let port = 18281;
    let status = 18282;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker-loop/worker.php"),
            "--worker",
            &workspace("fixtures/worker-loop/worker.php"),
            "--mode",
            "worker",
            "--children",
            "2",
            "--status-listen",
            &format!("127.0.0.1:{status}"),
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port).0 != 200 {
        std::thread::sleep(Duration::from_millis(100));
    }
    // Serve a few requests so the counter has something to report.
    for _ in 0..5 {
        let _ = get(port);
    }

    let (health_status, health) = get_path(status, "/health");
    let (metrics_status, metrics) = get_path(status, "/metrics");
    server.kill().ok();
    server.wait().ok();

    assert_eq!(health_status, 200, "health: {health:?}");
    assert_eq!(metrics_status, 200, "metrics: {metrics:?}");

    for metric in [
        "phrust_pool_children",
        "phrust_pool_busy",
        "phrust_requests_total",
        "phrust_zygote_restarts_total",
    ] {
        assert!(
            metrics.contains(metric),
            "{metric} missing from:\n{metrics}"
        );
    }
    // Prometheus text format: every metric needs a HELP and a TYPE, or a
    // scraper records it and no dashboard can say what it means.
    assert!(
        metrics.contains("# HELP phrust_pool_busy"),
        "metrics must be self-describing:\n{metrics}"
    );
    assert!(
        metrics.contains("phrust_pool_children 2"),
        "the pool size must be reported, got:\n{metrics}"
    );
}

#[test]
fn a_request_in_flight_survives_a_shutdown_signal() {
    // Killing the pool the moment SIGTERM arrives drops whatever was being
    // served — during a deploy, that is every customer mid-request. Waiting
    // forever is the opposite failure and a documented one: an unbounded grace
    // period leaves drained-but-running processes holding connections nobody
    // notices, because the listener is already free and the replacement starts
    // cleanly.
    //
    // So: stop accepting, let what is in flight finish, and bound the wait.
    let port = 18283;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/worker-loop/slow.php"),
            "--worker",
            &workspace("fixtures/worker-loop/slow.php"),
            "--mode",
            "worker",
            "--children",
            "2",
            "--shutdown-grace",
            "20",
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get_path(port, "/?ms=1").0 != 200 {
        std::thread::sleep(Duration::from_millis(100));
    }

    // A request that will still be running when the signal lands.
    let in_flight = std::thread::spawn(move || get_path(port, "/?ms=3000"));
    std::thread::sleep(Duration::from_millis(700));

    let pid = server.id().to_string();
    std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .expect("send SIGTERM");

    let (status, body) = in_flight.join().expect("in-flight request");
    let exited = server.wait().expect("server exits after draining");
    let _ = server.kill();

    assert_eq!(
        status, 200,
        "a request in flight when SIGTERM arrived was dropped: {body:?}"
    );
    assert!(
        body.contains("done=3000"),
        "the request must finish its work, got {body:?}"
    );
    assert!(
        exited.success() || exited.code().is_some(),
        "the server must exit rather than hang, got {exited:?}"
    );
}
