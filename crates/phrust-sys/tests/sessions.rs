//! What happens to $_SESSION when a child reuses a request context.
//!
//! Discovery test: sessions are module state with a lifecycle, not a
//! superglobal that gets rebuilt. This records what the two request-end modes
//! actually do, so the behaviour is documented rather than assumed.

use phrust_sys::{RequestEnd, RequestInfo};

fn fixture(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn request_with_session(sid: &str) -> RequestInfo {
    RequestInfo {
        method: "GET".into(),
        uri: "/".into(),
        query: String::new(),
        content_type: None,
        cookies: Some(format!("PHPSESSID={sid}")),
        server_vars: vec![
            ("REQUEST_METHOD".into(), "GET".into()),
            ("REQUEST_URI".into(), "/".into()),
        ],
        body: Vec::new(),
    }
}

fn serve(sid: &str, end: RequestEnd) -> String {
    let info = request_with_session(sid);
    phrust_sys::begin_request(&info).expect("begin request");
    phrust_sys::execute_file(&fixture("fixtures/globals/session.php")).expect("execute");
    String::from_utf8(phrust_sys::finish_request(end).body).expect("utf8")
}

fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no field {key} in:\n{body}"))
}

#[test]
fn sessions_do_not_leak_across_requests_on_a_reused_child() {
    let path = std::env::temp_dir().join(format!("phrust-sessions-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    phrust_sys::init(&format!(
        "session.save_path={}\nsession.use_strict_mode=0\n",
        path.display()
    ))
    .expect("engine init");
    phrust_sys::request_startup().expect("boot request");

    const SID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    let first = serve(SID_A, RequestEnd::Reuse);
    let second = serve(SID_B, RequestEnd::Reuse);

    println!("--- request 1 (sid A) ---\n{first}");
    println!("--- request 2 (sid B) ---\n{second}");

    assert_eq!(field(&first, "sid"), SID_A);
    assert_eq!(field(&first, "secret"), "secret-for-aaaaaa");

    // Regression guard for a cross-user data leak: without an explicit
    // session close between requests, PHP reports "a session is already
    // active", ignores request 2's session id, and serves request 1's session.
    assert_eq!(
        field(&second, "sid"),
        SID_B,
        "request 2 was served request 1's session - cross-user data leak"
    );
    assert_eq!(
        field(&second, "secret"),
        "secret-for-bbbbbb",
        "request 2 saw request 1's session contents"
    );
    assert_eq!(
        field(&second, "seen"),
        "1",
        "session state carried over between two different sessions"
    );

    // Isolation is only half the story: the session must also have been
    // written back, so returning to session A resumes where it left off.
    let third = serve(SID_A, RequestEnd::Reuse);
    println!("--- request 3 (sid A again) ---\n{third}");
    assert_eq!(field(&third, "sid"), SID_A);
    assert_eq!(
        field(&third, "seen"),
        "2",
        "session A was not persisted between requests"
    );
    assert_eq!(field(&third, "secret"), "secret-for-aaaaaa");
    std::fs::remove_dir_all(path).unwrap();
}
