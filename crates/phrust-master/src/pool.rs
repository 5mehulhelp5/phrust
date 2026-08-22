//! Dispatches requests to zygote children over the worker socket.

use std::path::PathBuf;

use phrust_proto::{Frame, HEADER_LEN, PhpRequest, decode, encode, payload_len};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// Children configured. Held separately because a `Semaphore` reports how
    /// many permits are free, not how many it started with.
    children: usize,
    dispatched: AtomicU64,
    failed: AtomicU64,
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
            children: concurrency,
            dispatched: AtomicU64::new(0),
            failed: AtomicU64::new(0),
        }
    }

    /// Children configured in this pool.
    pub fn children(&self) -> usize {
        self.children
    }

    /// Children currently serving a request.
    ///
    /// Equal to [`Pool::children`] means saturated: every child is busy and
    /// further requests are waiting for a permit. That wait is invisible from
    /// inside PHP — by the time the application runs, the waiting is over — so
    /// this is the only place it can be observed.
    pub fn busy(&self) -> usize {
        self.children.saturating_sub(self.permits.available_permits())
    }

    /// Requests dispatched to this pool since it was created.
    pub fn dispatched(&self) -> u64 {
        self.dispatched.load(Ordering::Relaxed)
    }

    /// Dispatches that did not produce a response.
    pub fn failed(&self) -> u64 {
        self.failed.load(Ordering::Relaxed)
    }

    /// Sends one request to a child and collects its response.
    pub async fn dispatch(&self, request: PhpRequest) -> Result<PhpResponse, PoolError> {
        let _permit = self
            .permits
            .acquire()
            .await
            .expect("pool semaphore is never closed");

        self.dispatched.fetch_add(1, Ordering::Relaxed);

        // Task 13 replaces connect-per-request with a connection pool.
        let mut stream = match UnixStream::connect(&self.socket_path).await {
            Ok(stream) => stream,
            Err(error) => {
                self.failed.fetch_add(1, Ordering::Relaxed);
                return Err(error.into());
            }
        };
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
