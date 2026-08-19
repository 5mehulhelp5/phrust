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

/// Pids of the zygote and its forked children.
///
/// Matching on the command line alone is not enough: any shell running this
/// test has the pattern in its own arguments. The check is on argv itself.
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
        .args(["-s", "--max-time", "30", &format!("http://127.0.0.1:{port}/")])
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).into_owned()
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
            let handles: Vec<_> = (0..CHILDREN * 4).map(|_| scope.spawn(move || get(port))).collect();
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

    let pids = worker_pids();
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
        println!("  pid={pid:<7} rss={:>6} MB  pss={:>6} MB", rss / 1024, pss / 1024);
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

/// Total PSS of the worker tree, in kB.
fn tree_pss() -> u64 {
    worker_pids()
        .iter()
        .filter_map(|pid| memory_of(*pid))
        .map(|(_, pss)| pss)
        .sum()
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
            "2",
            // The mode under test: children are never recycled.
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline && !get(port).contains("pid=") {
        std::thread::sleep(Duration::from_millis(100));
    }

    // Warm up first, so allocator growth is not mistaken for a leak.
    for _ in 0..WARMUP {
        let _ = get(port);
    }
    let before = tree_pss();

    for _ in 0..SAMPLE {
        let _ = get(port);
    }
    let after = tree_pss();

    server.kill().ok();
    server.wait().ok();

    let growth = after.saturating_sub(before);
    println!(
        "  pss before={} kB after={} kB growth={} kB over {SAMPLE} requests ({:.2} kB/request)",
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
