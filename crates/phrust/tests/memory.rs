//! Copy-on-write sharing across the worker tree.
//!
//! Spec §14.2 sets a kill criterion: if children share less than 40% of their
//! memory, the design's memory argument is false. This measures it.
//!
//! PSS (proportional set size) is the only honest metric here. RSS counts a
//! shared page in full against every process holding it, so summing RSS across
//! 16 children reports memory that does not exist. PSS divides each page by the
//! number of processes sharing it, so the sum across the tree is what the
//! machine actually pays.

use std::collections::HashSet;
use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

/// Pids of the zygote and its forked children, for one specific server.
///
/// Two filters, both necessary. Matching on the command line alone catches any
/// shell whose own arguments mention the pattern, so the check is on argv
/// itself. And matching every phrust zygote on the machine catches the servers
/// other tests are running concurrently, so the master's socket path — which it
/// names after its own pid — narrows it to this server's tree.
fn worker_pids_of(master: u32) -> Vec<u32> {
    let socket = format!("phrust-{master}.sock");
    worker_pids()
        .into_iter()
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .map(|raw| String::from_utf8_lossy(&raw).contains(&socket))
                .unwrap_or(false)
        })
        .collect()
}

fn worker_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    let entries = std::fs::read_dir("/proc").expect("read /proc");
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        let argv: Vec<&[u8]> = cmdline.split(|byte| *byte == 0).collect();
        let is_worker = argv
            .first()
            .is_some_and(|arg0| arg0.ends_with(b"/phrust") || arg0 == b"phrust")
            && argv.get(1).is_some_and(|arg1| *arg1 == b"zygote");
        if is_worker {
            pids.push(pid);
        }
    }
    pids
}

/// Reads (RSS, PSS) in kB from a process's rollup.
fn memory_of(pid: u32) -> Option<(u64, u64)> {
    let rollup = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    let field = |name: &str| -> Option<u64> {
        rollup
            .lines()
            .find(|line| line.starts_with(name))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse().ok())
    };
    Some((field("Rss:")?, field("Pss:")?))
}

fn get(port: u16) -> String {
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "30",
            &format!("http://127.0.0.1:{port}/"),
        ])
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A request that fills every superglobal, which is where leaks hide.
///
/// A plain request exercises only `$_SERVER`; parameters, cookies and uploads
/// each take a different path through PHP and leak independently.
fn get_rich(port: u16) -> String {
    let query: String = (1..=30).map(|i| format!("p{i}=vvvvvvvvvv&")).collect();
    let cookies: String = (1..=20).map(|i| format!("c{i}=yyyyyyyyyy; ")).collect();
    let form: String = (1..=30).map(|i| format!("f{i}=wwwwwwwwww&")).collect();
    let output = std::process::Command::new("curl")
        .args([
            "-s",
            "-g",
            "--max-time",
            "30",
            "-b",
            &cookies,
            "-H",
            "X-Pad: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "-d",
            &form,
            &format!("http://127.0.0.1:{port}/?{query}"),
        ])
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Starts a server on `port` with the given recycling policy.
fn start_pool(port: u16, requests_per_child: &str) -> std::process::Child {
    let server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--boot",
            &workspace("fixtures/memory/boot.php"),
            "--handler",
            &workspace("fixtures/memory/handler.php"),
            "--children",
            "2",
            // These measure a heap inherited through fork(), which only the
            // fork-per-request model produces.
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            requests_per_child,
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline && !get(port).contains("pid=") {
        std::thread::sleep(Duration::from_millis(100));
    }
    server
}

#[test]
fn children_share_most_of_their_memory() {
    const CHILDREN: usize = 8;
    const MINIMUM_SHARING: f64 = 0.40; // spec §14.2 kill criterion
    let port = 18120;

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--boot",
            &workspace("fixtures/memory/boot.php"),
            "--handler",
            &workspace("fixtures/memory/handler.php"),
            "--children",
            &CHILDREN.to_string(),
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline && !get(port).contains("pid=") {
        std::thread::sleep(Duration::from_millis(100));
    }

    // Every child must actually serve traffic, or an untouched child would
    // flatter the result: it has written to nothing, so it shares everything.
    let mut serving: HashSet<String> = HashSet::new();
    for _ in 0..8 {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..CHILDREN * 4)
                .map(|_| scope.spawn(move || get(port)))
                .collect();
            for handle in handles {
                if let Some(pid) = handle
                    .join()
                    .ok()
                    .and_then(|body| Some(body.split_whitespace().next()?.to_owned()))
                {
                    serving.insert(pid);
                }
            }
        });
    }

    let pids = worker_pids_of(server.id());
    let measurements: Vec<(u32, u64, u64)> = pids
        .iter()
        .filter_map(|pid| memory_of(*pid).map(|(rss, pss)| (*pid, rss, pss)))
        .collect();

    server.kill().ok();
    server.wait().ok();

    let total_rss: u64 = measurements.iter().map(|(_, rss, _)| rss).sum();
    let total_pss: u64 = measurements.iter().map(|(_, _, pss)| pss).sum();
    let sharing = 1.0 - (total_pss as f64 / total_rss as f64);

    for (pid, rss, pss) in &measurements {
        println!(
            "  pid={pid:<7} rss={:>6} MB  pss={:>6} MB",
            rss / 1024,
            pss / 1024
        );
    }
    println!(
        "  ── total rss={} MB  total pss={} MB  sharing={:.1}%  ({} children served)",
        total_rss / 1024,
        total_pss / 1024,
        sharing * 100.0,
        serving.len()
    );

    // Vacuity guards: a tiny heap, or workers that never ran, would make the
    // sharing figure meaningless.
    assert!(
        measurements.len() > CHILDREN / 2,
        "only {} worker processes found; the tree is not what this measures",
        measurements.len()
    );
    assert!(
        total_rss > 200 * 1024,
        "the worker tree holds only {} MB, too little heap for this to mean anything",
        total_rss / 1024
    );
    assert!(
        serving.len() >= CHILDREN / 2,
        "only {} distinct children served requests; untouched children flatter \
         the sharing figure because they have written to nothing",
        serving.len()
    );

    assert!(
        sharing >= MINIMUM_SHARING,
        "copy-on-write sharing is {:.1}%, below the {:.0}% kill criterion in \
         spec §14.2. The memory argument for the zygote design does not hold.",
        sharing * 100.0,
        MINIMUM_SHARING * 100.0
    );
}

/// The zygote's own pid: the worker process whose parent is the master.
fn zygote_of(master: u32) -> Option<u32> {
    worker_pids_of(master).into_iter().find(|pid| {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                // ppid is the fourth field, after a comm that may contain spaces.
                let tail = stat.rsplit_once(')').map(|(_, rest)| rest)?;
                tail.split_whitespace().nth(1)?.parse::<u32>().ok()
            })
            .is_some_and(|ppid| ppid == master)
    })
}

/// Wait for both replacement children to be resident before measuring.
/// A response can arrive while one child is still exiting. Comparing
/// snapshots with different sets of sharers can move PSS by several MiB.
fn zygote_pss(master: u32, zygote: u32) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let mut before = worker_pids_of(master);
        std::thread::sleep(Duration::from_millis(25));
        if before.len() != 3 || !before.contains(&zygote) {
            continue;
        }
        let sample = memory_of(zygote);
        let mut after = worker_pids_of(master);
        before.sort_unstable();
        after.sort_unstable();
        if before == after
            && let Some((_, pss)) = sample
            && pss > 0
        {
            return pss;
        }
    }
    panic!("expected the original zygote and two stable children for a PSS sample");
}

/// PSS of the PHP heap and shared memory for the two-child reuse tests.
/// File-backed PSS can jump by 10 MiB when an unrelated PHP process exits
/// and stops sharing libphp. Keep total PSS for the sharing test above.
fn resident_pool_pss(master: u32) -> u64 {
    let pids = worker_pids_of(master);
    assert_eq!(
        pids.len(),
        3,
        "expected the zygote and both reused children"
    );
    pids.iter()
        .map(|pid| {
            let rollup = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
                .expect("resident child must still exist");
            let pss = |field: &str| -> u64 {
                rollup
                    .lines()
                    .find(|line| line.starts_with(field))
                    .and_then(|line| line.split_whitespace().nth(1))
                    .and_then(|value| value.parse().ok())
                    .expect("missing PSS field")
            };
            pss("Pss:") - pss("Pss_File:")
        })
        .sum()
}

/// Requests until the zygote's PSS stops climbing, and returns that plateau.
///
/// A fixed warmup is a guess about how long the ramp lasts, and the guess was
/// wrong: on a cold page cache one run measured 56 MB climbing to the 69 MB
/// plateau that the next two runs started at, and reported the ramp as a 13 MB
/// leak. The ramp is not a leak — PSS is a *proportional* share, so the zygote's
/// figure moves as forked children come and go sharing its pages, and it only
/// settles once the heap is fully resident and the child population is steady.
///
/// Measuring from the plateau is what makes the growth assertion mean what it
/// says. Returns the last sample if it never settles, so a genuine unbounded
/// leak still fails rather than looping.
fn warm_until_stable(port: u16, master: u32, zygote: u32) -> u64 {
    const BATCH: usize = 200;
    const SETTLED_KB: u64 = 512;
    const GIVE_UP_AFTER: usize = 12;

    let mut previous = zygote_pss(master, zygote);
    for _ in 0..GIVE_UP_AFTER {
        for _ in 0..BATCH {
            assert!(get_rich(port).contains("pid="));
        }
        let current = zygote_pss(master, zygote);
        if current.abs_diff(previous) < SETTLED_KB {
            return current;
        }
        previous = current;
    }
    previous
}

#[test]
fn fork_per_request_zygote_memory_is_stable() {
    // Every superglobal is
    // exercised: query string, POST body, cookies and a padded header, because
    // each takes a different path through PHP and an earlier fix that only
    // covered $_SERVER looked complete against plain requests.
    const SAMPLE: usize = 800;
    const MAX_GROWTH_KB: u64 = 512;

    let port = 18122;
    let mut server = start_pool(port, "1");

    // Measure the ZYGOTE, not the whole tree. At requests_per_child = 1
    // children fork and exit continuously, so the tree's total PSS at any
    // instant depends on how many exist and how warm they are - several
    // megabytes of sampling noise that would swamp the signal, and which made
    // an earlier version of this test pass alone and fail in the suite. The
    // zygote never serves a request, so anything accumulating in the server
    // rather than in a short-lived child shows up there, and nothing else does.
    let zygote = zygote_of(server.id()).expect("server must have a zygote");
    let before = warm_until_stable(port, server.id(), zygote);
    let processes_before = worker_pids_of(server.id()).len();

    for _ in 0..SAMPLE {
        assert!(get_rich(port).contains("pid="));
    }

    let after = zygote_pss(server.id(), zygote);
    let processes_after = worker_pids_of(server.id()).len();

    server.kill().ok();
    server.wait().ok();

    let growth = after.saturating_sub(before);
    println!(
        "  zygote {before} kB -> {after} kB over {SAMPLE} rich requests; processes {processes_before} -> {processes_after}"
    );
    assert!(before > 0, "the zygote was not measured");
    assert!(
        growth < MAX_GROWTH_KB,
        "the zygote grew {growth} kB over {SAMPLE} requests"
    );
    // Children that are never reaped would accumulate here.
    assert!(
        processes_after <= processes_before + 2,
        "the worker tree grew from {processes_before} to {processes_after} processes"
    );
}

#[test]
fn a_reused_child_does_not_leak_memory_per_request() {
    // Reported from the browser demo: PSS climbing with every request. A warm
    // child never runs PHP's request shutdown, so anything not released
    // explicitly is gone for that child's lifetime — and at a few kB a request
    // that is unbounded.
    const WARMUP: usize = 300;
    const SAMPLE: usize = 1200;
    // A little growth is expected: PHP's allocator does not return every arena
    // to the OS. A kilobyte per request is not growth, it is a leak.
    const MAX_GROWTH_KB: u64 = 1024;

    let port = 18121;
    let mut server = start_pool(port, "0");

    // Warm up first, so allocator growth is not mistaken for a leak.
    for _ in 0..WARMUP {
        assert!(get(port).contains("pid="));
    }
    let before = resident_pool_pss(server.id());

    for _ in 0..SAMPLE {
        assert!(get(port).contains("pid="));
    }
    let after = resident_pool_pss(server.id());

    server.kill().ok();
    server.wait().ok();

    let growth = after.saturating_sub(before);
    println!(
        "  non-file PSS before={} kB after={} kB growth={} kB over {SAMPLE} requests ({:.2} kB/request)",
        before,
        after,
        growth,
        growth as f64 / SAMPLE as f64
    );

    assert!(before > 0, "no worker tree was measured");
    assert!(
        growth < MAX_GROWTH_KB,
        "a reused child leaked {growth} kB over {SAMPLE} requests \
         ({:.2} kB per request), which is unbounded over its lifetime",
        growth as f64 / SAMPLE as f64
    );
}

#[test]
fn reused_fork_children_release_query_form_and_cookie_data() {
    // The filter extension retained roughly 11 KiB per rich request before
    // we started releasing its input arrays on every SAPI cycle.
    const SAMPLE: usize = 600;
    const MAX_GROWTH_KB: u64 = 1024;
    let port = 18123;
    let mut server = start_pool(port, "0");

    for _ in 0..200 {
        assert!(get_rich(port).contains("pid="));
    }
    let before = resident_pool_pss(server.id());
    for _ in 0..SAMPLE {
        assert!(get_rich(port).contains("pid="));
    }
    let after = resident_pool_pss(server.id());

    server.kill().ok();
    server.wait().ok();

    assert!(before > 0 && after > 0, "no worker tree was measured");
    let growth = after.saturating_sub(before);
    assert!(
        growth < MAX_GROWTH_KB,
        "rich requests grew the pool by {growth} KiB"
    );
}
