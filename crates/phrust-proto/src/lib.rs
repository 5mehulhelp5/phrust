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

/// Length of the frame header in bytes.
pub const HEADER_LEN: usize = 4;

/// Returns the protocol version this build speaks.
///
/// The master refuses to dispatch to a child reporting a different version,
/// which turns a mid-upgrade mismatch into a clear error instead of a
/// corrupted frame stream.
pub const fn protocol_version() -> u32 {
    1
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
    ResponseChunk(Vec<u8>),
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
    let payload = postcard::to_allocvec(frame).expect("frames are always encodable");
    let mut wire = Vec::with_capacity(HEADER_LEN + payload.len());
    wire.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    wire.extend_from_slice(&payload);
    wire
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
        assert_eq!(protocol_version(), 1);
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
