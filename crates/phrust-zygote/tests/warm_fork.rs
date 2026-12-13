//! Children forked from the zygote share one bootstrap.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use phrust_proto::{Frame, HEADER_LEN, PhpRequest, decode, encode, payload_len};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn request(socket: &std::path::Path) -> String {
    let mut stream = UnixStream::connect(socket).expect("connect to zygote");
    let mut preamble = [0];
    stream.read_exact(&mut preamble).expect("child accepted");
    assert_eq!(preamble, [phrust_proto::ACCEPTED]);
    let frame = Frame::Request(PhpRequest {
        method: "GET".into(),
        uri: "/".into(),
        query: String::new(),
        headers: Vec::new(),
        body: Vec::new(),
        remote_addr: "127.0.0.1".into(),
        script_filename: String::new(),
        script_name: String::new(),
        path_info: String::new(),
    });
    stream.write_all(&encode(&frame)).expect("send request");

    let mut body = String::new();
    loop {
        let mut header = [0u8; HEADER_LEN];
        stream.read_exact(&mut header).expect("read header");
        let mut payload = vec![0u8; payload_len(&header)];
        stream.read_exact(&mut payload).expect("read payload");
        match decode(&payload).expect("decode") {
            Frame::ResponseChunk(bytes) => body.push_str(&String::from_utf8_lossy(&bytes)),
            Frame::ResponseEnd { .. } => break,
            Frame::Fatal(message) => panic!("child reported fatal: {message}"),
            _ => {}
        }
    }
    body
}

fn field(response: &str, index: usize) -> &str {
    response
        .split_whitespace()
        .nth(index)
        .unwrap_or_else(|| panic!("malformed response: {response:?}"))
}

#[test]
fn all_children_share_one_bootstrap() {
    let dir = std::env::temp_dir().join(format!("phrust-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("worker.sock");

    let mut zygote = std::process::Command::new(env!("CARGO_BIN_EXE_phrust-zygote-testbin"))
        .arg(&socket)
        .arg(workspace("fixtures/warm/boot.php"))
        .arg(workspace("fixtures/warm/handler.php"))
        .arg("4") // children
        .arg("0") // requests_per_child: unlimited
        .spawn()
        .expect("spawn zygote");

    let deadline = Instant::now() + Duration::from_secs(30);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "zygote never bound its socket");
        std::thread::sleep(Duration::from_millis(20));
    }

    let responses: Vec<String> = (0..8).map(|_| request(&socket)).collect();

    zygote.kill().ok();
    zygote.wait().ok();
    std::fs::remove_dir_all(&dir).ok();

    let boot_ids: HashSet<&str> = responses.iter().map(|r| field(r, 0)).collect();
    let pids: HashSet<&str> = responses.iter().map(|r| field(r, 1)).collect();

    assert_eq!(
        boot_ids.len(),
        1,
        "the bootstrap ran more than once: {boot_ids:?}\nresponses: {responses:#?}"
    );
    assert!(
        !pids.is_empty(),
        "no child served a request: {responses:#?}"
    );
}
