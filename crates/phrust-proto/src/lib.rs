//! Wire protocol between the phrust master and its PHP children.
//!
//! Both ends are Rust, so this protocol is entirely internal. Nothing here is
//! visible to PHP code, which is what allows applications to run unmodified.
//!
//! Frames are a 4-byte little-endian payload length followed by a postcard
//! encoding. This crate performs no IO: the child reads blocking, the master
//! reads async, and the codec is shared between them.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use serde::{Deserialize, Serialize};

// Postcard stores a byte slice and a sequence of u8 identically. Use its
// bulk copy path for request and response bodies instead of visiting each byte.
mod body {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(bytes)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        <&[u8]>::deserialize(deserializer).map(<[u8]>::to_vec)
    }
}

/// Length of the frame header in bytes.
pub const HEADER_LEN: usize = 4;

/// Includes room for encoding and metadata above the 32 MiB body limit.
pub const MAX_FRAME_LEN: usize = 34 * 1024 * 1024;

/// Sent before every request, including the first one on a connection.
pub const ACCEPTED: u8 = 3;

/// Returns the protocol version in the connection preamble.
pub const fn protocol_version() -> u32 {
    ACCEPTED as u32
}

/// Failures decoding a frame.
#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    /// The payload was truncated, corrupt, or from another protocol version.
    #[error("malformed frame: {0}")]
    Malformed(#[from] postcard::Error),
}

/// One HTTP request, as handed to a child.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpRequest {
    /// HTTP method, uppercase.
    pub method: String,
    /// Path component of the request target, percent-decoded.
    pub uri: String,
    /// Raw query string without the leading `?`.
    pub query: String,
    /// Request headers, in the order received.
    pub headers: Vec<(String, String)>,
    /// Request body, empty when there is none.
    #[serde(with = "body")]
    pub body: Vec<u8>,
    /// Peer address, surfaced to PHP as `REMOTE_ADDR`.
    pub remote_addr: String,
    /// Absolute path of the script to execute.
    ///
    /// Empty when the server runs a single fixed handler, in which case the
    /// child uses its configured one.
    pub script_filename: String,
    /// Value for `SCRIPT_NAME`, as the client addressed it.
    pub script_name: String,
    /// Value for `PATH_INFO`; empty when the script was addressed directly.
    pub path_info: String,
}

/// A message in either direction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frame {
    /// Master to child: serve this request.
    Request(PhpRequest),
    /// Child to master: response status and headers.
    ResponseHead {
        /// HTTP status code.
        status: u16,
        /// Response headers.
        headers: Vec<(String, String)>,
    },
    /// Child to master: a piece of the response body.
    ResponseChunk(#[serde(with = "body")] Vec<u8>),
    /// Child to master: the response is complete.
    ///
    /// `child_exiting` tells the master this child has reached its
    /// `requests_per_child` limit, so the connection must not be reused.
    ResponseEnd {
        /// Whether the child is about to exit.
        child_exiting: bool,
    },
    /// Child to master: PHP bailed out; the child is about to exit.
    Fatal(String),
}

/// Encodes a frame, including its length header.
pub fn encode(frame: &Frame) -> Vec<u8> {
    append(Vec::new(), frame)
}

fn append(mut wire: Vec<u8>, frame: &Frame) -> Vec<u8> {
    let start = wire.len();
    wire.extend_from_slice(&[0; HEADER_LEN]);
    let mut wire = postcard::to_extend(frame, wire).expect("frames are always encodable");
    let len = (wire.len() - start - HEADER_LEN) as u32;
    wire[start..start + HEADER_LEN].copy_from_slice(&len.to_le_bytes());
    wire
}

/// Batch the three frames of a buffered response into one socket write.
pub fn encode_response(
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    child_exiting: bool,
) -> Vec<u8> {
    let mut wire = append(Vec::new(), &Frame::ResponseHead { status, headers });
    // Reserve room for the chunk and both remaining frames' metadata.
    wire.reserve(body.len() + 2 * HEADER_LEN + 8);
    let wire = append(wire, &Frame::ResponseChunk(body));
    append(wire, &Frame::ResponseEnd { child_exiting })
}

/// Decodes a frame payload — the bytes *after* the length header.
pub fn decode(payload: &[u8]) -> Result<Frame, ProtoError> {
    Ok(postcard::from_bytes(payload)?)
}

/// Reads the payload length out of a frame header.
pub fn payload_len(header: &[u8; HEADER_LEN]) -> usize {
    u32::from_le_bytes(*header) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_version_is_stable() {
        assert_eq!(protocol_version(), 3);
    }

    #[test]
    fn batched_response_keeps_individual_frame_boundaries() {
        let headers = vec![("x-name".into(), "test".into())];
        let body = vec![0xff; 65536];
        let batch = encode_response(201, headers.clone(), body.clone(), true);
        let frames = [
            Frame::ResponseHead {
                status: 201,
                headers,
            },
            Frame::ResponseChunk(body),
            Frame::ResponseEnd {
                child_exiting: true,
            },
        ];
        assert_eq!(batch, frames.iter().flat_map(encode).collect::<Vec<_>>());
    }

    #[test]
    fn header_declares_payload_length() {
        let wire = encode(&Frame::ResponseEnd {
            child_exiting: true,
        });
        let header: [u8; HEADER_LEN] = wire[..HEADER_LEN].try_into().unwrap();
        assert_eq!(payload_len(&header), wire.len() - HEADER_LEN);
    }
}
