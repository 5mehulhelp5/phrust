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

        // Counted at this boundary so every way an exchange can fail — refused
        // connect, dead child, undecodable frame, PHP fatal — is one failure.
        // Counting inside individual error paths is how the metric came to
        // exclude the commonest failure, a PHP fatal.
        let result = self.exchange(request).await;
        if result.is_err() {
            self.failed.fetch_add(1, Ordering::Relaxed);
        }
        result
    }

    async fn exchange(&self, request: PhpRequest) -> Result<PhpResponse, PoolError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tokio::net::UnixListener;

    fn request() -> PhpRequest {
        PhpRequest {
            method: "GET".to_owned(),
            uri: "/".to_owned(),
            query: String::new(),
            headers: Vec::new(),
            body: Vec::new(),
            remote_addr: "127.0.0.1".to_owned(),
            script_filename: String::new(),
            script_name: String::new(),
            path_info: String::new(),
        }
    }

    /// A socket path unique to one test, so parallel tests cannot collide.
    fn socket_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("phrust-pool-test-{}-{name}.sock", std::process::id()))
    }

    /// Accepts one connection, reads the request frame, answers with `frames`,
    /// and closes.
    async fn one_shot_child(listener: UnixListener, frames: Vec<Frame>) {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut header = [0u8; HEADER_LEN];
        stream.read_exact(&mut header).await.expect("request header");
        let mut payload = vec![0u8; payload_len(&header)];
        stream.read_exact(&mut payload).await.expect("request payload");
        for frame in &frames {
            stream.write_all(&encode(frame)).await.expect("response frame");
        }
    }

    async fn dispatch_against(name: &str, frames: Vec<Frame>) -> (Pool, Result<PhpResponse, PoolError>) {
        let path = socket_path(name);
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind test socket");
        let child = tokio::spawn(one_shot_child(listener, frames));
        let pool = Pool::new(path.clone(), 1);
        let result = pool.dispatch(request()).await;
        child.await.expect("child task");
        let _ = std::fs::remove_file(&path);
        (pool, result)
    }

    #[tokio::test]
    async fn a_dispatch_that_cannot_connect_counts_as_failed() {
        let pool = Pool::new(PathBuf::from("/nonexistent/phrust-test.sock"), 1);
        let result = pool.dispatch(request()).await;
        assert!(result.is_err());
        assert_eq!(pool.failed(), 1);
    }

    #[tokio::test]
    async fn a_php_fatal_counts_as_failed() {
        // Regression: only the connect path counted, so the canonical failure —
        // a PHP fatal that becomes a 502 — left the counter at zero forever.
        let (pool, result) =
            dispatch_against("fatal", vec![Frame::Fatal("boom".to_owned())]).await;
        assert!(matches!(result, Err(PoolError::Fatal(_))));
        assert_eq!(pool.failed(), 1, "a fatal is a dispatch that produced no response");
    }

    #[tokio::test]
    async fn a_child_that_vanishes_mid_response_counts_as_failed() {
        // No frames at all: the child reads the request and drops the
        // connection, which the master sees as EOF where a frame should be.
        let (pool, result) = dispatch_against("vanish", Vec::new()).await;
        assert!(matches!(result, Err(PoolError::Io(_))));
        assert_eq!(pool.failed(), 1, "an EOF mid-response produced no response");
    }

    #[tokio::test]
    async fn a_successful_dispatch_is_not_a_failure() {
        let (pool, result) = dispatch_against(
            "ok",
            vec![
                Frame::ResponseHead { status: 200, headers: Vec::new() },
                Frame::ResponseChunk(b"hello".to_vec()),
                Frame::ResponseEnd { child_exiting: false },
            ],
        )
        .await;
        let response = result.expect("a complete response");
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"hello");
        assert_eq!(pool.dispatched(), 1);
        assert_eq!(pool.failed(), 0);
    }
}
