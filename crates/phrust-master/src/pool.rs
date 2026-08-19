//! Dispatches requests to zygote children over the worker socket.

use std::path::PathBuf;

use phrust_proto::{Frame, HEADER_LEN, PhpRequest, decode, encode, payload_len};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::Semaphore;

/// A response assembled from a child's frames.
#[derive(Debug)]
pub struct PhpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response headers.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
}

/// Failures dispatching to a child.
#[derive(Debug, thiserror::Error)]
pub enum PoolError {
    /// The worker socket could not be reached or the child vanished.
    #[error("worker socket: {0}")]
    Io(#[from] std::io::Error),
    /// A child sent a frame that could not be decoded.
    #[error("protocol: {0}")]
    Proto(#[from] phrust_proto::ProtoError),
    /// PHP bailed out while serving.
    #[error("php fatal: {0}")]
    Fatal(String),
}

/// The set of children the master may dispatch to.
#[derive(Debug)]
pub struct Pool {
    socket_path: PathBuf,
    permits: Semaphore,
}

impl Pool {
    /// Creates a pool bounded to `concurrency` in-flight requests.
    ///
    /// The bound should match the zygote's child count: a child serves exactly
    /// one request at a time, so more in-flight requests than children would
    /// simply queue inside the kernel where the master cannot see them.
    pub fn new(socket_path: PathBuf, concurrency: usize) -> Self {
        Self {
            socket_path,
            permits: Semaphore::new(concurrency),
        }
    }

    /// Sends one request to a child and collects its response.
    pub async fn dispatch(&self, request: PhpRequest) -> Result<PhpResponse, PoolError> {
        let _permit = self
            .permits
            .acquire()
            .await
            .expect("pool semaphore is never closed");

        // Task 13 replaces connect-per-request with a connection pool.
        let mut stream = UnixStream::connect(&self.socket_path).await?;
        stream.write_all(&encode(&Frame::Request(request))).await?;

        let mut response = PhpResponse {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        };

        loop {
            let mut header = [0u8; HEADER_LEN];
            stream.read_exact(&mut header).await?;
            let mut payload = vec![0u8; payload_len(&header)];
            stream.read_exact(&mut payload).await?;

            match decode(&payload)? {
                Frame::ResponseHead { status, headers } => {
                    response.status = status;
                    response.headers = headers;
                }
                Frame::ResponseChunk(bytes) => response.body.extend_from_slice(&bytes),
                Frame::ResponseEnd { .. } => break,
                Frame::Fatal(message) => return Err(PoolError::Fatal(message)),
                Frame::Request(_) => break,
            }
        }

        Ok(response)
    }
}
