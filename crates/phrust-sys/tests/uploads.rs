//! `$_FILES` is populated from a multipart body.

use phrust_sys::RequestInfo;

fn fixture(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

fn field<'a>(body: &'a str, key: &str) -> &'a str {
    body.lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no field {key} in:\n{body}"))
}

#[test]
fn multipart_uploads_populate_files_and_post() {
    phrust_sys::init("").expect("engine init");
    phrust_sys::request_startup().expect("boot request");

    const BOUNDARY: &str = "phrustBoundary42";
    let body = format!(
        "--{BOUNDARY}\r\n\
         Content-Disposition: form-data; name=\"field\"\r\n\r\n\
         plain-value\r\n\
         --{BOUNDARY}\r\n\
         Content-Disposition: form-data; name=\"upload\"; filename=\"invoice.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n\
         hello upload\r\n\
         --{BOUNDARY}--\r\n"
    );
    let content_type = format!("multipart/form-data; boundary={BOUNDARY}");

    let info = RequestInfo {
        method: "POST".into(),
        uri: "/upload".into(),
        query: String::new(),
        content_type: Some(content_type.clone()),
        cookies: None,
        server_vars: vec![
            ("REQUEST_METHOD".into(), "POST".into()),
            ("REQUEST_URI".into(), "/upload".into()),
            ("CONTENT_TYPE".into(), content_type),
            ("CONTENT_LENGTH".into(), body.len().to_string()),
        ],
        body: body.into_bytes(),
    };

    phrust_sys::begin_request(&info).expect("begin request");
    phrust_sys::execute_file(&fixture("fixtures/globals/dump.php")).expect("execute");
    let parts = phrust_sys::finish_request(phrust_sys::RequestEnd::Reuse);
    let body = String::from_utf8(parts.body).expect("utf8");

    assert_eq!(field(&body, "files"), "upload", "$_FILES was not populated");
    assert_eq!(field(&body, "file.name"), "invoice.txt");
    assert_eq!(field(&body, "file.body"), "hello upload");
    assert_eq!(
        field(&body, "post.field"),
        "plain-value",
        "multipart non-file fields must still reach $_POST"
    );
}
