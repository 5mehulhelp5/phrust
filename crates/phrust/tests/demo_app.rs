//! The browser demo renders, and shows what it claims to show.

use std::collections::HashSet;
use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn curl(args: &[&str]) -> String {
    let output = std::process::Command::new("curl")
        .args(["-s", "-g", "--max-time", "30"])
        .args(args)
        .output()
        .expect("curl");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Extracts the text of the card following a given label.
fn card_value<'a>(html: &'a str, label: &str) -> &'a str {
    let anchor = format!(">{label}</div>");
    let start = html
        .find(&anchor)
        .unwrap_or_else(|| panic!("no card labelled {label:?}"))
        + anchor.len();
    let rest = &html[start..];
    let open = rest.find("class=\"value\">").expect("card value") + "class=\"value\">".len();
    let end = rest[open..].find("</div>").expect("card end");
    rest[open..open + end].trim()
}

#[test]
fn the_demo_page_shows_one_bootstrap_across_many_children() {
    let port = 18140;
    let base = format!("http://127.0.0.1:{port}");

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--boot",
            &workspace("fixtures/demo/boot.php"),
            "--handler",
            &workspace("fixtures/demo/app.php"),
            "--children",
            "4",
            // The demo is about the warm zygote, so it names that model
            // explicitly rather than relying on whatever the default is.
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "0",
        ])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline && !curl(&[&base]).contains("Boot id") {
        std::thread::sleep(Duration::from_millis(100));
    }

    let pages: Vec<String> = (0..12).map(|_| curl(&[&base])).collect();

    // A GET with array syntax, a POST, and a cookie all reach the page.
    let with_query = curl(&[&format!("{base}/?q=hello&tags[]=one&tags[]=two")]);
    let with_post = curl(&["-b", "demo=yes", "-d", "name=jakub", &base]);

    server.kill().ok();
    server.wait().ok();

    assert!(
        pages[0].contains("<!doctype html>"),
        "the demo did not render HTML:\n{}",
        &pages[0][..pages[0].len().min(400)]
    );

    let boot_ids: HashSet<&str> = pages
        .iter()
        .map(|page| card_value(page, "Boot id"))
        .collect();
    assert_eq!(
        boot_ids.len(),
        1,
        "the bootstrap ran more than once: {boot_ids:?}"
    );

    let pids: HashSet<&str> = pages
        .iter()
        .map(|page| card_value(page, "Child pid"))
        .collect();
    assert!(
        pids.len() > 1,
        "every request was served by the same child, so the demo shows nothing \
         about forking: {pids:?}"
    );

    // The page reports its own memory from /proc; it must find the tree.
    let sharing = card_value(&pages[0], "Shared");
    let percent: f64 = sharing
        .trim_end_matches('%')
        .parse()
        .unwrap_or_else(|_| panic!("unreadable sharing figure: {sharing:?}"));
    assert!(
        percent > 10.0,
        "the demo read {percent}% sharing, which means it did not find the \
         worker tree in /proc"
    );

    assert!(
        with_query.contains("hello") && with_query.contains("one"),
        "the GET form values did not reach $_GET"
    );
    assert!(
        with_post.contains("jakub"),
        "the POST field did not reach $_POST"
    );
    assert!(
        with_post.contains("demo"),
        "the cookie did not reach $_COOKIE"
    );
}
