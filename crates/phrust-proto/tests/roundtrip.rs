//! Every frame survives encode/decode unchanged.

use phrust_proto::{Frame, HEADER_LEN, PhpRequest, decode, encode, payload_len};
use proptest::prelude::*;

proptest! {
    #[test]
    fn request_frames_roundtrip(
        method in "[A-Z]{3,7}",
        uri in "/[a-z0-9/]{0,64}",
        query in "[a-z0-9=&]{0,64}",
        body in proptest::collection::vec(any::<u8>(), 0..4096),
    ) {
        let frame = Frame::Request(PhpRequest {
            method,
            uri,
            query,
            headers: vec![("host".into(), "localhost".into())],
            body,
            remote_addr: "10.0.0.1".into(),
            script_filename: "/srv/app/index.php".into(),
            script_name: "/index.php".into(),
            path_info: "/blog/post".into(),
        });

        let wire = encode(&frame);
        let header: [u8; HEADER_LEN] = wire[..HEADER_LEN].try_into().unwrap();
        prop_assert_eq!(payload_len(&header), wire.len() - HEADER_LEN);
        prop_assert_eq!(decode(&wire[HEADER_LEN..]).unwrap(), frame);
    }

    #[test]
    fn chunk_frames_roundtrip(bytes in proptest::collection::vec(any::<u8>(), 0..8192)) {
        let frame = Frame::ResponseChunk(bytes);
        let wire = encode(&frame);
        prop_assert_eq!(decode(&wire[HEADER_LEN..]).unwrap(), frame);
    }

    #[test]
    fn head_frames_roundtrip(status in 100u16..600, count in 0usize..8) {
        let headers: Vec<(String, String)> = (0..count)
            .map(|i| (format!("x-header-{i}"), format!("value {i}")))
            .collect();
        let frame = Frame::ResponseHead { status, headers };
        let wire = encode(&frame);
        prop_assert_eq!(decode(&wire[HEADER_LEN..]).unwrap(), frame);
    }
}

#[test]
fn truncated_payload_is_an_error_not_a_panic() {
    let wire = encode(&Frame::Request(PhpRequest {
        method: "POST".into(),
        uri: "/checkout".into(),
        query: String::new(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: vec![1, 2, 3, 4, 5, 6, 7, 8],
        remote_addr: "10.0.0.1".into(),
        script_filename: "/srv/app/index.php".into(),
        script_name: "/index.php".into(),
        path_info: String::new(),
    }));
    assert!(decode(&wire[HEADER_LEN..wire.len() - 4]).is_err());
}
