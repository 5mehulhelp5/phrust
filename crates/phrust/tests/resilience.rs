//! The server survives children dying, in every way a child can die.

use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

/// Starts a server on `port` and returns the handle once it answers.
fn start(port: u16, children: &str) -> std::process::Child {
    start_with(port, children, "0")
}

/// Starts a server with an explicit `requests_per_child`.
fn start_with(port: u16, children: &str, requests_per_child: &str) -> std::process::Child {
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &workspace("fixtures/resilience/handler.php"),
            "--children",
            children,
            "--requests-per-child",
            requests_per_child,
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if get(port, "/").0 == 200 {
            return server;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Leave nothing running behind a failed test.
    server.kill().ok();
    server.wait().ok();
    panic!("server on port {port} never became ready");
}

/// Returns (status, body) for a GET.
fn get(port: u16, path: &str) -> (u16, String) {
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "10",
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

#[test]
fn a_php_fatal_returns_500_and_the_server_keeps_serving() {
    let port = 18101;
    let mut server = start(port, "1");
    let before = get(port, "/").1;
    let (status, body) = get(port, "/fatal");
    let (next_status, next_body) = get(port, "/");

    server.kill().ok();
    server.wait().ok();

    assert_eq!(
        status, 500,
        "a PHP fatal is the application's failure, not a bad gateway; got body: {body:?}"
    );
    assert_eq!(body, "Internal Server Error");
    assert_ne!(before, next_body, "child must retire after a fatal");
    assert_eq!(
        next_status, 200,
        "the server must keep serving after a fatal, got: {next_body:?}"
    );
}

/// Response headers for a path, lowercased.
fn headers(port: u16, path: &str) -> String {
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "-D",
            "-",
            "-o",
            "/dev/null",
            "--max-time",
            "20",
            &format!("http://127.0.0.1:{port}{path}"),
        ])
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).to_lowercase()
}

fn pid_of(body: &str) -> String {
    body.split_whitespace()
        .find_map(|field| field.strip_prefix("pid="))
        .unwrap_or_else(|| panic!("no pid in response: {body:?}"))
        .to_owned()
}

fn kill(pid: &str) {
    std::process::Command::new("kill")
        .args(["-9", pid])
        .status()
        .expect("kill");
}

#[test]
fn a_child_killed_mid_request_returns_502_and_the_pool_recovers() {
    let port = 18102;
    // One child, so the request in flight is certain to be the one killed.
    let mut server = start(port, "1");

    // Control: the same slow request succeeds when nothing kills the child.
    // Without this, a 502 below would prove nothing about the kill.
    let (control_status, control_body) = get(port, "/slow");
    assert_eq!(
        control_status, 200,
        "the control request must succeed, else the test proves nothing: {control_body:?}"
    );

    let (_, body) = get(port, "/");
    let victim = pid_of(&body);

    // Serve a slow request, then kill the child while it is still working.
    let slow = std::thread::spawn(move || get(port, "/slow"));
    std::thread::sleep(Duration::from_millis(150));
    kill(&victim);

    let started = Instant::now();
    let (status, body) = slow.join().expect("slow request thread");
    let elapsed = started.elapsed();

    // The pool must be usable again immediately afterwards.
    let recovered: Vec<(u16, String)> = (0..3).map(|_| get(port, "/")).collect();

    server.kill().ok();
    server.wait().ok();

    assert_eq!(
        status, 502,
        "a request whose child died must fail as a bad gateway, got body: {body:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "the request hung for {elapsed:?} after its child died"
    );
    for (status, body) in &recovered {
        assert_eq!(*status, 200, "the pool did not recover: {body:?}");
    }
    assert_ne!(
        pid_of(&recovered[0].1),
        victim,
        "requests are being served by the pid that was killed"
    );
}

#[test]
fn killing_children_under_load_fails_only_their_own_requests() {
    let port = 18103;
    const CHILDREN: usize = 4;
    const CONCURRENT: usize = 8;
    let mut server = start(port, "4");

    // Learn some child pids, so the kills land on real workers.
    let mut pids: Vec<String> = Vec::new();
    for _ in 0..12 {
        let pid = pid_of(&get(port, "/").1);
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    assert!(
        pids.len() >= 2,
        "expected several children to serve requests, saw {pids:?}"
    );
    let victims: Vec<String> = pids.into_iter().take(2).collect();

    // Every child is busy on a slow request, then two of them are killed.
    let started = Instant::now();
    let results: Vec<(u16, String)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..CONCURRENT)
            .map(|_| scope.spawn(move || get(port, "/slow")))
            .collect();

        std::thread::sleep(Duration::from_millis(150));
        for pid in &victims {
            kill(pid);
        }

        handles
            .into_iter()
            .map(|handle| handle.join().expect("request thread"))
            .collect()
    });
    let elapsed = started.elapsed();

    let recovered: Vec<(u16, String)> = (0..CHILDREN).map(|_| get(port, "/")).collect();

    server.kill().ok();
    server.wait().ok();

    let failed = results.iter().filter(|(status, _)| *status != 200).count();
    let succeeded = results.iter().filter(|(status, _)| *status == 200).count();
    println!(
        "  killed {} children, {failed} failed, {succeeded} succeeded, statuses {:?}",
        victims.len(),
        results
            .iter()
            .map(|(status, _)| *status)
            .collect::<Vec<_>>()
    );

    // Without this the `failed <= victims.len()` assertion below is vacuous:
    // if the kills never landed on a busy child, zero failures would "pass"
    // while proving nothing about isolation.
    assert!(
        failed > 0,
        "no request failed, so the kills never landed mid-request and this test \
         proves nothing - the timing needs adjusting"
    );

    assert!(
        elapsed < Duration::from_secs(20),
        "requests hung for {elapsed:?} after two children were killed"
    );
    assert!(
        failed <= victims.len(),
        "killing {} children failed {failed} requests; only the requests those \
         children were serving may fail. Statuses: {:?}",
        victims.len(),
        results
            .iter()
            .map(|(status, _)| *status)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        succeeded,
        CONCURRENT - failed,
        "some requests neither succeeded nor failed cleanly"
    );
    for (status, body) in &recovered {
        assert_eq!(
            *status, 200,
            "the pool did not return to strength: {body:?}"
        );
    }
}

#[test]
fn a_failing_boot_script_stops_the_server_starting() {
    let port = 18104;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--boot",
            &workspace("fixtures/resilience/bad-boot.php"),
            "--handler",
            &workspace("fixtures/resilience/handler.php"),
            "--children",
            "2",
            // A boot script belongs to fork-per-request; no other model keeps
            // what it builds. Without this the server refuses for that reason
            // instead, and never reaches the failing script at all.
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "1",
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = server.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            // Kill before panicking: a survivor holds the port and this
            // binary's stdout, which hangs the whole test target.
            server.kill().ok();
            server.wait().ok();
            panic!("the server neither exited nor refused: a half-booted zygote is serving");
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    assert!(
        !status.success(),
        "a failing boot script must be a non-zero exit, got {status}"
    );
    assert_eq!(
        get(port, "/").0,
        0,
        "nothing may be listening after a failed boot"
    );
}

#[test]
fn a_boot_script_is_refused_when_the_model_would_discard_it() {
    // Silently ignoring it was worse than either alternative: the operator
    // believes the application is warm, every request pays the bootstrap, and
    // a broken boot script is never even executed to fail.
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            "127.0.0.1:18112",
            "--boot",
            &workspace("fixtures/resilience/handler.php"),
            "--handler",
            &workspace("fixtures/resilience/handler.php"),
            "--children",
            "1",
            "--mode",
            "request-cycle",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = server.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            server.kill().ok();
            server.wait().ok();
            panic!("an unusable boot script must stop the server, not be ignored");
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    let mut stderr = String::new();
    if let Some(pipe) = server.stderr.as_mut() {
        use std::io::Read;
        let _ = pipe.read_to_string(&mut stderr);
    }

    assert!(!status.success(), "must exit non-zero, got {status}");
    assert!(
        stderr.contains("fork-per-request"),
        "the error must name the model that would use it:\n{stderr}"
    );
}

#[test]
fn the_master_restarts_a_dead_zygote() {
    let port = 18105;
    // requests_per_child=1 is essential: with children that never exit, killing
    // the zygote leaves them orphaned but still serving, and this test would
    // pass without the master ever noticing. Recycling children means the pool
    // can only survive if something replaces them.
    let mut server = start_with(port, "2", "1");

    // The zygote is the child process of the master that owns the workers.
    let zygote = std::process::Command::new("pgrep")
        .args(["-f", "phrust zygote"])
        .output()
        .expect("pgrep");
    let zygote_pid = String::from_utf8_lossy(&zygote.stdout)
        .lines()
        .next()
        .expect("a zygote process")
        .trim()
        .to_owned();

    kill(&zygote_pid);

    // Drain any children that outlived their zygote. Each serves one more
    // request and exits, so without a replacement zygote the pool is empty
    // after this and every later request must fail.
    for _ in 0..4 {
        let _ = get(port, "/");
    }

    // Give the master time to notice and rebuild.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = (0u16, String::new());
    while Instant::now() < deadline {
        last = get(port, "/");
        if last.0 == 200 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    // Not one lucky request - the pool must be genuinely working again.
    let after: Vec<u16> = (0..3).map(|_| get(port, "/").0).collect();

    server.kill().ok();
    server.wait().ok();

    assert_eq!(
        last.0, 200,
        "the master never recovered from its zygote dying: {last:?}"
    );
    assert!(
        after.iter().all(|status| *status == 200),
        "the pool is not sustainably serving after the zygote died: {after:?}"
    );
}

/// Counts the zygote and its forked children, which share its command line.
fn worker_process_count() -> usize {
    let output = std::process::Command::new("pgrep")
        .args(["-f", "phrust zygote"])
        .output()
        .expect("pgrep");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
}

#[test]
fn restarting_the_zygote_does_not_leave_orphaned_children() {
    let port = 18106;
    const CHILDREN: usize = 4;
    // Children that never recycle: an orphan would survive indefinitely.
    let mut server = start_with(port, "4", "0");

    // Make sure every child has been forked and is alive.
    for _ in 0..12 {
        assert_eq!(get(port, "/").0, 200);
    }
    let before = worker_process_count();

    let zygote = std::process::Command::new("pgrep")
        .args(["-f", "phrust zygote"])
        .output()
        .expect("pgrep");
    let zygote_pid = String::from_utf8_lossy(&zygote.stdout)
        .lines()
        .next()
        .expect("a zygote process")
        .trim()
        .to_owned();

    kill(&zygote_pid);

    // Wait for the master to rebuild the pool.
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if get(port, "/").0 == 200 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    for _ in 0..12 {
        let _ = get(port, "/");
    }
    std::thread::sleep(Duration::from_millis(500));

    let after = worker_process_count();

    server.kill().ok();
    server.wait().ok();

    println!("  worker processes before={before} after={after}");
    assert!(
        before >= CHILDREN,
        "expected at least {CHILDREN} workers before the kill, saw {before}"
    );
    assert!(
        after <= before,
        "restarting the zygote leaked orphaned children: {before} workers before, \
         {after} after. Children forked by the dead zygote keep their memory and \
         never serve another request."
    );
}

#[test]
fn killing_the_master_takes_the_whole_worker_tree_with_it() {
    // A master killed outright cannot run its own shutdown. Nothing else will
    // ever clean up its zygote or children, so they must not outlive it -
    // otherwise every crash or `kill -9` leaks a full pool's worth of memory.
    let baseline = worker_process_count();

    let port = 18107;
    let mut server = start_with(port, "4", "0");
    for _ in 0..8 {
        assert_eq!(get(port, "/").0, 200);
    }
    let running = worker_process_count();

    // SIGKILL: the master gets no chance to tidy up.
    server.kill().ok();
    server.wait().ok();

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut remaining = worker_process_count();
    while remaining > baseline && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        remaining = worker_process_count();
    }

    println!("  workers baseline={baseline} running={running} remaining={remaining}");
    assert!(
        running > baseline,
        "the server never started any workers: baseline={baseline} running={running}"
    );
    assert!(
        remaining <= baseline,
        "killing the master left {} worker processes behind",
        remaining - baseline
    );
}

#[test]
fn a_declaring_handler_needs_either_recycling_or_worker_mode() {
    // A constraint of the fork-per-request model, kept honest by a test.
    //
    // Re-executing the handler in a child that still has PHP's function table
    // populated fatals with "Cannot redeclare". Two things avoid it:
    // recycling the child after one request, or worker mode, where PHP's
    // request shutdown clears the table between requests. This test covers the
    // first; `worker_mode.rs` covers the second.
    let handler = workspace("fixtures/resilience/redeclare.php");

    // Default recycling: every request succeeds.
    let port = 18108;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &handler,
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
    while Instant::now() < deadline && get(port, "/").0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }
    let recycled: Vec<u16> = (0..8).map(|_| get(port, "/").0).collect();
    server.kill().ok();
    server.wait().ok();

    assert!(
        recycled.iter().all(|status| *status == 200),
        "with requests_per_child=1 a declaring handler must always work: {recycled:?}"
    );

    // Reused children: the second request on a child hits the redeclaration.
    let port = 18109;
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--handler",
            &handler,
            "--children",
            "1",
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get(port, "/").0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }
    let reused: Vec<(u16, String)> = (0..4).map(|_| get(port, "/")).collect();
    server.kill().ok();
    server.wait().ok();

    let failures: Vec<&(u16, String)> =
        reused.iter().filter(|(status, _)| *status != 200).collect();
    assert!(
        !failures.is_empty(),
        "a reused fork-per-request child no longer hits redeclaration; the \
         constraint in warm-request-mechanism.md would be obsolete: {reused:?}"
    );
    assert!(
        failures
            .iter()
            .all(|(status, body)| *status == 500 && body == "Internal Server Error")
    );
}

#[test]
fn a_clean_exit_is_not_a_fatal_error() {
    // Symfony's Runtime calls exit() at the end of every request, and so does
    // a great deal of ordinary PHP. Treating that as a fatal turns every
    // successful response into a 500.
    let port = 18111;
    let mut server = start_with(port, "2", "0");

    let (redirect_status, redirect_body) = get(port, "/redirect-then-exit");
    // Whatever the redirect set must not still be in place for the next
    // request on the same child.
    let after_redirect = headers(port, "/");
    let (exit_status, exit_body) = get(port, "/exit-ok");
    // The child must still be usable afterwards: exit() is not a reason to
    // throw away a warm interpreter.
    let after: Vec<u16> = (0..4).map(|_| get(port, "/").0).collect();

    server.kill().ok();
    server.wait().ok();

    assert_eq!(
        redirect_status, 302,
        "a redirect followed by exit() must keep its status, got body: {redirect_body:?}"
    );
    assert_eq!(
        exit_status, 200,
        "exit(0) must not become a 500, got body: {exit_body:?}"
    );
    assert!(
        exit_body.contains("exited-cleanly"),
        "output written before exit() must reach the client: {exit_body:?}"
    );
    assert!(
        after.iter().all(|status| *status == 200),
        "a status code leaked from one request into the next: {after:?}"
    );
    assert!(
        !after_redirect.contains("location:"),
        "a Location header leaked from the previous request:\n{after_redirect}"
    );
    assert!(
        after_redirect.contains("200"),
        "the status line leaked from the previous request:\n{after_redirect}"
    );
}
