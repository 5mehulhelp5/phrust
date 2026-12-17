//! Dispatch to zygote children over a socket or to dedicated PHP threads.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use phrust_proto::{Frame, HEADER_LEN, PhpRequest, decode, encode, payload_len};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

mod local;
pub use local::{LocalReply, LocalWorker, LocalWorkers};

#[derive(Debug)]
enum Backend {
    Socket(PathBuf),
    InProcess(local::Dispatch),
}

const MAX_OUTPUT: usize = 32 * 1024 * 1024;
const QUEUE_TIMEOUT: Duration = Duration::from_secs(10);

/// A response assembled from a child's frames.
#[derive(Debug)]
pub struct PhpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response headers.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
    allocation: OwnedSemaphorePermit,
}

struct BufferedBody {
    data: Vec<u8>,
    _allocation: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for BufferedBody {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

impl PhpResponse {
    /// Hyper may retain the bytes after the service returns. Keep that
    /// part of the output reservation attached until the last write.
    pub(crate) fn into_body(mut self) -> bytes::Bytes {
        let allocation = self
            .allocation
            .split(self.body.len())
            .expect("bounded response");
        bytes::Bytes::from_owner(BufferedBody {
            data: self.body,
            _allocation: allocation,
        })
    }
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
    /// No worker permit became available in time.
    #[error("pool queue timeout")]
    Busy,
    /// Worker response deadline elapsed.
    #[error("worker exchange timeout")]
    Timeout,
    /// The child exceeded the buffered protocol limit.
    #[error("response too large")]
    TooLarge,
}

/// A socket stays with one child. Never hold the lock across I/O or an await.
#[derive(Debug, Default)]
struct Idle {
    sockets: Mutex<VecDeque<UnixStream>>,
    returned: Notify,
}

impl Idle {
    fn put(&self, stream: UnixStream) {
        self.sockets.lock().unwrap().push_back(stream);
        self.returned.notify_one();
    }

    fn take_ready(&self) -> Option<UnixStream> {
        loop {
            let stream = self.sockets.lock().unwrap().pop_front()?;
            // A worker can stop looping, die, or spend time in application
            // code between calls. Don't wait behind it while others are free.
            // Even a dead child may have left an unread acknowledgement.
            let mut byte = [0];
            if matches!(stream.try_read(&mut byte), Ok(1))
                && byte[0] == phrust_proto::ACCEPTED
                && matches!(stream.try_read(&mut byte), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
            {
                return Some(stream);
            }
        }
    }
}

/// Upper bounds in microseconds. The final bucket tracks everything slower.
pub(crate) const BOUNDS: [u64; 9] = [500, 1000, 2500, 5000, 10000, 50000, 100000, 500000, 1000000];

#[derive(Default, Debug)]
pub(crate) struct DispatchStats {
    pub queued: AtomicUsize,
    pub busy_errors: AtomicU64,
    pub timeouts: AtomicU64,
    pub latency: [AtomicU64; BOUNDS.len() + 1],
    pub micros: AtomicU64,
}

/// Cancellation before pickup must release the queue gauge as well.
struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The set of children the master may dispatch to.
#[derive(Debug)]
pub struct Pool {
    pub(crate) stats: DispatchStats,
    backend: Backend,
    idle: Arc<Idle>,
    permits: Arc<Semaphore>,
    outputs: Arc<Semaphore>,
    live: Arc<AtomicUsize>,
    deadline_probe: std::sync::OnceLock<fn() -> usize>,
    draining: AtomicBool,
    exchange_timeout: Duration,
    /// Children configured. Held separately because a `Semaphore` reports how
    /// many permits are free, not how many it started with.
    children: usize,
    dispatched: Arc<AtomicU64>,
    failed: Arc<AtomicU64>,
}

impl Pool {
    /// The output budget must fit in Tokio's semaphore as well as usize.
    pub fn supports_concurrency(concurrency: usize) -> bool {
        concurrency > 0 && concurrency <= Semaphore::MAX_PERMITS / MAX_OUTPUT - 4
    }

    /// Creates a pool bounded to `concurrency` in-flight requests.
    ///
    /// The bound should match the zygote's child count: a child serves exactly
    /// one request at a time, so more in-flight requests than children would
    /// simply queue inside the kernel where the master cannot see them.
    pub fn new(socket_path: PathBuf, concurrency: usize) -> Self {
        Self::with_backend(Backend::Socket(socket_path), concurrency)
    }

    fn with_backend(backend: Backend, concurrency: usize) -> Self {
        Self {
            stats: DispatchStats::default(),
            backend,
            idle: Arc::new(Idle::default()),
            permits: Arc::new(Semaphore::new(concurrency)),
            // One in-flight response per child plus 128 MiB of slow readers.
            outputs: Arc::new(Semaphore::new((concurrency + 4) * MAX_OUTPUT)),
            live: Arc::new(AtomicUsize::new(0)),
            deadline_probe: std::sync::OnceLock::new(),
            draining: AtomicBool::new(false),
            exchange_timeout: Duration::from_secs(65),
            children: concurrency,
            dispatched: Arc::new(AtomicU64::new(0)),
            failed: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Bind before spawning the zygote. Each child holds a connection from
    /// its first accept loop until exit, including while it is serving PHP.
    pub fn supervised(
        socket: PathBuf,
        children: usize,
        seconds: u32,
    ) -> std::io::Result<Arc<Self>> {
        let path = socket.with_extension("live");
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(path)?;
        let mut pool = Self::new(socket, children);
        // Allow time for IPC and for the kernel to close a timed-out child's socket.
        pool.exchange_timeout = Duration::from_secs(u64::from(seconds) + 5);
        let pool = Arc::new(pool);
        let observer = Arc::downgrade(&pool);
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(pair) => pair,
                    Err(error) => {
                        tracing::warn!(%error, "worker readiness accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let Some(pool) = observer.upgrade() else {
                    break;
                };
                pool.live.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(async move {
                    let _ = stream.read_u8().await;
                    pool.live.fetch_sub(1, Ordering::Relaxed);
                });
            }
        });
        Ok(pool)
    }

    /// Children that have entered their accept loop and are still alive.
    pub fn live(&self) -> usize {
        self.live.load(Ordering::Relaxed).min(self.children)
    }

    /// Install the ZTS registry probe before starting the HTTP server.
    pub fn set_deadline_probe(&self, probe: fn() -> usize) {
        self.deadline_probe
            .set(probe)
            .expect("deadline probe already installed");
    }

    /// In-process workers past their execution deadline.
    pub fn overdue(&self) -> usize {
        self.deadline_probe.get().map_or(0, |probe| probe())
    }

    /// Whether this pool is ready to receive traffic.
    pub fn ready(&self) -> bool {
        !self.draining.load(Ordering::Relaxed) && self.live() > self.overdue()
    }

    /// Mark this pool unavailable to readiness probes during shutdown.
    pub fn begin_drain(&self) {
        self.draining.store(true, Ordering::Relaxed);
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
        self.children
            .saturating_sub(self.permits.available_permits())
    }

    /// Requests dispatched to this pool since it was created.
    pub fn dispatched(&self) -> u64 {
        self.dispatched.load(Ordering::Relaxed)
    }

    /// Dispatches that did not produce a response.
    pub fn failed(&self) -> u64 {
        self.failed.load(Ordering::Relaxed)
    }

    async fn connect(path: &std::path::Path) -> io::Result<UnixStream> {
        let mut stream = UnixStream::connect(path).await?;
        if stream.read_u8().await? != phrust_proto::ACCEPTED {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(stream)
    }

    async fn checkout(&self, path: &std::path::Path) -> io::Result<UnixStream> {
        // Grow the FIFO to include newly booted children even with serial
        // traffic. Liveness is only a hint (a child could just have exited),
        // so never hold up a ready socket for more than a millisecond.
        let spare = self.live().saturating_sub(self.busy());
        if spare > 0
            && (1..=spare).contains(&self.idle.sockets.lock().unwrap().len())
            && let Ok(Ok(stream)) = timeout(Duration::from_millis(1), Self::connect(path)).await
        {
            return Ok(stream);
        }

        // During recycling there can be fewer live children than permits.
        // A child returning on an existing socket can serve a waiter even
        // when no child is available to accept a new connection.
        let connecting = Self::connect(path);
        tokio::pin!(connecting);
        loop {
            let returned = self.idle.returned.notified();
            tokio::pin!(returned);
            returned.as_mut().enable();
            if let Some(stream) = self.idle.take_ready() {
                return Ok(stream);
            }
            tokio::select! {
                _ = returned => continue,
                result = &mut connecting => return result,
            }
        }
    }

    /// Sends one request to a child and collects its response.
    pub async fn dispatch(&self, request: PhpRequest) -> Result<PhpResponse, PoolError> {
        let start = tokio::time::Instant::now();
        let result = self.dispatch_inner(request, start + QUEUE_TIMEOUT).await;
        let elapsed = start.elapsed().as_micros() as u64;
        let bucket = BOUNDS.partition_point(|bound| *bound < elapsed);
        self.stats.latency[bucket].fetch_add(1, Ordering::Relaxed);
        self.stats.micros.fetch_add(elapsed, Ordering::Relaxed);
        match &result {
            Err(PoolError::Busy) => {
                self.stats.busy_errors.fetch_add(1, Ordering::Relaxed);
            }
            Err(PoolError::Timeout) => {
                self.stats.timeouts.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        result
    }

    fn waiting(&self) -> Waiting<'_> {
        self.stats.queued.fetch_add(1, Ordering::Relaxed);
        Waiting(&self.stats.queued)
    }

    async fn dispatch_inner(
        &self,
        request: PhpRequest,
        deadline: tokio::time::Instant,
    ) -> Result<PhpResponse, PoolError> {
        let waiting = self.waiting();
        // A reservation bounds both queued work and buffered replies. Local
        // workers take their execution permit at pickup, so a busy thread
        // can take the next request without waiting for an HTTP task.
        let allocation = tokio::time::timeout_at(
            deadline,
            self.outputs.clone().acquire_many_owned(MAX_OUTPUT as u32),
        )
        .await
        .map_err(|_| PoolError::Busy)?
        .map_err(|_| PoolError::Busy)?;
        let path = match &self.backend {
            Backend::Socket(path) => path,
            Backend::InProcess(local) => {
                return self
                    .dispatch_local(local, request, allocation, deadline, waiting)
                    .await;
            }
        };
        let permit = tokio::time::timeout_at(deadline, self.permits.clone().acquire_owned())
            .await
            .map_err(|_| PoolError::Busy)?
            .expect("pool semaphore is never closed");
        // Wait for the child to actually accept before sending the request.
        // A cancelled or expired connection in the socket backlog carries
        // no PHP work and can be discarded safely.
        let accepted = tokio::time::timeout_at(deadline, self.checkout(path))
            .await
            .map_err(|_| PoolError::Busy)?;
        drop(waiting);
        self.dispatched.fetch_add(1, Ordering::Relaxed);
        let stream = accepted.inspect_err(|_| {
            self.failed.fetch_add(1, Ordering::Relaxed);
        })?;

        // Once dispatched the child can commit side effects even if the
        // HTTP client leaves. Only the exchange task may release this slot.
        let failed = self.failed.clone();
        let idle = self.idle.clone();
        let limit = self.exchange_timeout;
        tokio::spawn(async move {
            let _permit = permit;
            let result = timeout(limit, Self::exchange(stream, request, allocation, &idle))
                .await
                .unwrap_or(Err(PoolError::Timeout));
            if result.is_err() {
                failed.fetch_add(1, Ordering::Relaxed);
            }
            result
        })
        .await
        .map_err(std::io::Error::other)?
    }

    async fn exchange(
        mut stream: UnixStream,
        request: PhpRequest,
        allocation: OwnedSemaphorePermit,
        idle: &Idle,
    ) -> Result<PhpResponse, PoolError> {
        stream.write_all(&encode(&Frame::Request(request))).await?;

        let mut response = PhpResponse {
            allocation,
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        };

        loop {
            let mut header = [0u8; HEADER_LEN];
            stream.read_exact(&mut header).await?;
            let length = payload_len(&header);
            if length > phrust_proto::MAX_FRAME_LEN {
                return Err(PoolError::TooLarge);
            }
            let mut payload = vec![0u8; length];
            stream.read_exact(&mut payload).await?;

            match decode(&payload)? {
                Frame::ResponseHead { status, headers } => {
                    response.status = status;
                    response.headers = headers;
                }
                Frame::ResponseChunk(bytes) => {
                    if response.body.len() + bytes.len() > MAX_OUTPUT {
                        return Err(PoolError::TooLarge);
                    }
                    if response.body.is_empty() {
                        response.body = bytes;
                    } else {
                        response.body.extend_from_slice(&bytes);
                    }
                }
                Frame::ResponseEnd { child_exiting } => {
                    if !child_exiting {
                        idle.put(stream);
                    }
                    break;
                }
                Frame::Fatal(message) => return Err(PoolError::Fatal(message)),
                Frame::Request(_) => return Err(PoolError::Io(io::ErrorKind::InvalidData.into())),
            }
        }

        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    // Poll once on the current thread to put a dispatch in the queue.
    // Yielding in the second branch would let the clock advance.
    async fn pending<F: std::future::Future>(mut future: std::pin::Pin<&mut F>) {
        tokio::select! {
            biased;
            _ = &mut future => panic!("dispatch finished before pickup"),
            _ = std::future::ready(()) => {}
        }
    }

    #[tokio::test]
    #[cfg(feature = "queue-notifications")]
    async fn queue_stream_signals_existing_work_new_work_and_shutdown() {
        use std::io::{ErrorKind, Read};
        let (pool, workers) = Pool::in_process(1, Duration::from_secs(5));
        let worker = workers.register();
        let mut job = Box::pin(pool.dispatch(request()));
        pending(job.as_mut()).await;
        let mut stream = worker.notification_stream().unwrap();
        assert!(worker.notification_stream().is_err());
        let mut buf = [0; 8];
        assert_eq!(stream.read(&mut buf).unwrap(), 1);
        assert_eq!(
            stream.read(&mut buf).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        worker.receive().unwrap().1.respond(200, vec![], vec![]);
        job.await.unwrap();
        assert!(worker.receive_timeout(Duration::ZERO).is_none());
        let mut later = Box::pin(pool.dispatch(request()));
        pending(later.as_mut()).await;
        assert_eq!(stream.read(&mut buf).unwrap(), 1);
        drop(later);
        assert!(worker.receive_timeout(Duration::ZERO).is_none());
        pool.cancel_queued();
        assert_eq!(stream.read(&mut buf).unwrap(), 1);
        assert!(workers.is_closed());
    }

    #[tokio::test]
    #[cfg(feature = "queue-notifications")]
    async fn notify_one_available_loop_per_job_and_all_parked_loops_on_close() {
        use std::io::{ErrorKind, Read};
        let (pool, workers) = Pool::in_process(2, Duration::from_secs(5));
        let a = workers.register();
        let b = workers.register();
        let mut sa = a.notification_stream().unwrap();
        let mut sb = b.notification_stream().unwrap();
        let mut buf = [0; 8];
        let mut first = Box::pin(pool.dispatch(request()));
        pending(first.as_mut()).await;
        assert_eq!(sa.read(&mut buf).unwrap(), 1);
        assert_eq!(sb.read(&mut buf).unwrap_err().kind(), ErrorKind::WouldBlock);
        let (_, held) = a.receive_timeout(Duration::ZERO).unwrap();
        let mut next = Box::pin(pool.dispatch(request()));
        pending(next.as_mut()).await;
        assert_eq!(sb.read(&mut buf).unwrap(), 1);
        b.receive_timeout(Duration::ZERO)
            .unwrap()
            .1
            .respond(200, vec![], vec![]);
        next.await.unwrap();
        held.respond(200, vec![], vec![]);
        first.await.unwrap();
        for w in [&a, &b, &a] {
            assert!(w.receive_timeout(Duration::ZERO).is_none());
        }
        pool.cancel_queued();
        assert_eq!(sa.read(&mut buf).unwrap(), 1);
        assert_eq!(sb.read(&mut buf).unwrap(), 1);
    }

    #[tokio::test]
    async fn one_local_worker_can_complete_bounded_requests_out_of_order() {
        let (pool, workers) = Pool::in_process(2, Duration::from_secs(5));
        let worker = workers.register();
        let capacity = pool.outputs.available_permits();
        let poll = || worker.receive_timeout(Duration::ZERO);
        assert!(poll().is_none());
        let start = std::time::Instant::now();
        let timeout = Duration::from_millis(2);
        assert!(worker.receive_timeout(timeout).is_none());
        assert!(start.elapsed() >= timeout);
        assert!(!workers.is_closed());
        assert!(worker.receive_timeout(Duration::MAX).is_none());

        let mut jobs = ["/slow", "/fast", "/next"].map(|path| {
            Box::pin(pool.dispatch(PhpRequest {
                uri: path.to_owned(),
                ..request()
            }))
        });
        for job in &mut jobs {
            pending(job.as_mut()).await;
        }
        let [mut slow, fast, next] = jobs;
        let (a, first) = poll().unwrap();
        let (b, second) = poll().unwrap();
        assert_eq!(pool.busy(), 2);
        assert!(poll().is_none());
        assert_eq!(pool.dispatched(), 2);
        second.respond(200, vec![], b.uri.into_bytes());
        assert_eq!(fast.await.unwrap().body, b"/fast");
        pending(slow.as_mut()).await;
        let (c, third) = poll().unwrap();
        third.respond(200, vec![], c.uri.into_bytes());
        assert_eq!(next.await.unwrap().body, b"/next");
        assert_eq!(pool.busy(), 1);
        first.respond(200, vec![], a.uri.into_bytes());
        assert_eq!(slow.await.unwrap().body, b"/slow");
        assert_eq!(pool.busy(), 0);
        assert_eq!(pool.outputs.available_permits(), capacity);
        pool.cancel_queued();
        assert!(poll().is_none());
        assert!(workers.is_closed());
    }

    #[tokio::test]
    async fn cancelled_local_work_releases_capacity_and_preserves_fifo() {
        let (pool, workers) = Pool::in_process(1, Duration::from_secs(5));
        let worker = workers.register();
        let capacity = pool.outputs.available_permits();
        let dispatch = |path: &str| {
            pool.dispatch(PhpRequest {
                uri: path.to_owned(),
                ..request()
            })
        };
        let mut first = Box::pin(dispatch("/first"));
        pending(first.as_mut()).await;
        let mut gone = Box::pin(dispatch("/gone"));
        pending(gone.as_mut()).await;
        let mut last = Box::pin(dispatch("/last"));
        pending(last.as_mut()).await;
        assert_eq!(pool.busy(), 0);
        assert_eq!(pool.dispatched(), 0);
        assert_eq!(pool.outputs.available_permits(), capacity - 3 * MAX_OUTPUT);
        assert_eq!(pool.stats.queued.load(Ordering::Relaxed), 3);
        drop(gone);
        assert_eq!(pool.stats.queued.load(Ordering::Relaxed), 2);
        assert_eq!(pool.outputs.available_permits(), capacity - 2 * MAX_OUTPUT);
        pool.begin_drain();
        assert!(!pool.ready());
        for path in ["/first", "/last"] {
            let (req, reply) = worker.receive().unwrap();
            assert_eq!(req.uri, path);
            assert_eq!(pool.busy(), 1);
            reply.respond(200, vec![], req.uri.into_bytes());
        }
        assert_eq!(pool.dispatched(), 2);
        let buffered = first.await.unwrap().into_body();
        assert_eq!(last.await.unwrap().body, b"/last");
        assert_eq!(pool.stats.queued.load(Ordering::Relaxed), 0);
        assert_eq!(pool.outputs.available_permits(), capacity - buffered.len());
        drop(buffered);
        assert_eq!(pool.outputs.available_permits(), capacity);
    }

    #[tokio::test]
    async fn local_disconnect_after_pickup_keeps_the_worker_and_output_reserved() {
        let (pool, workers) = Pool::in_process(1, Duration::from_secs(5));
        let worker = workers.register();
        let capacity = pool.outputs.available_permits();
        let mut job = Box::pin(pool.dispatch(request()));
        pending(job.as_mut()).await;
        let (_, reply) = worker.receive().unwrap();
        drop(job); // HTTP has not yet observed the start notification.
        assert_eq!(pool.dispatched(), 1);
        assert_eq!(pool.busy(), 1);
        assert_eq!(pool.outputs.available_permits(), capacity - MAX_OUTPUT);
        reply.respond(200, vec![], vec![]);
        assert_eq!(pool.busy(), 0);
        assert_eq!(pool.outputs.available_permits(), capacity);
    }

    #[tokio::test]
    async fn local_timeout_is_measured_from_pickup_and_cannot_free_the_worker() {
        let (pool, workers) = Pool::in_process(1, Duration::from_millis(5));
        let worker = workers.register();
        let mut job = Box::pin(pool.dispatch(request()));
        pending(job.as_mut()).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        pending(job.as_mut()).await;
        let (_, reply) = worker.receive().unwrap();
        assert!(matches!(job.await, Err(PoolError::Timeout)));
        assert_eq!(pool.failed(), 1);
        assert_eq!(pool.busy(), 1);
        drop(reply);
        assert_eq!(pool.busy(), 0);
    }

    #[tokio::test]
    async fn a_worker_skips_stale_jobs_even_before_the_timer_is_polled() {
        let (pool, workers) = Pool::in_process(1, Duration::from_secs(5));
        let worker = workers.register();
        let Backend::InProcess(local) = &pool.backend else {
            unreachable!()
        };
        let allocation = pool
            .outputs
            .clone()
            .try_acquire_many_owned(MAX_OUTPUT as u32)
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(10);
        let mut expired =
            Box::pin(pool.dispatch_local(local, request(), allocation, deadline, pool.waiting()));
        pending(expired.as_mut()).await;
        tokio::time::sleep_until(deadline).await;
        let mut valid = Box::pin(pool.dispatch(PhpRequest {
            uri: "/next".into(),
            ..request()
        }));
        pending(valid.as_mut()).await;
        let (request, reply) = worker.receive().unwrap();
        assert_eq!(request.uri, "/next");
        reply.respond(201, vec![], vec![]);
        assert!(matches!(expired.await, Err(PoolError::Busy)));
        assert_eq!(valid.await.unwrap().status, 201);
        assert_eq!(pool.dispatched(), 1);
    }

    #[tokio::test]
    async fn local_expiry_and_forced_shutdown_abandon_unclaimed_requests() {
        let (pool, workers) = Pool::in_process(1, Duration::from_secs(5));
        let worker = workers.register();
        let Backend::InProcess(local) = &pool.backend else {
            unreachable!()
        };
        let capacity = pool.outputs.available_permits();
        let allocation = pool
            .outputs
            .clone()
            .try_acquire_many_owned(MAX_OUTPUT as u32)
            .unwrap();
        let expired = pool.dispatch_local(
            local,
            request(),
            allocation,
            tokio::time::Instant::now(),
            pool.waiting(),
        );
        assert!(matches!(expired.await, Err(PoolError::Busy)));
        assert_eq!(pool.outputs.available_permits(), capacity);

        let mut waiting = Vec::new();
        // One more than the total budget. The last job waits outside the FIFO.
        for _ in 0..=capacity / MAX_OUTPUT {
            let mut job = Box::pin(pool.dispatch(request()));
            pending(job.as_mut()).await;
            waiting.push(job);
        }
        assert_eq!(pool.outputs.available_permits(), 0);
        pool.cancel_queued();
        assert!(worker.receive().is_none());
        for job in waiting {
            assert!(matches!(job.await, Err(PoolError::Busy)));
        }
        assert_eq!(pool.dispatched(), 0);
        assert_eq!(pool.outputs.available_permits(), capacity);
    }

    #[tokio::test]
    async fn local_shutdown_wakes_both_sides() {
        let (pool, workers) = Pool::in_process(1, Duration::from_secs(5));
        let mut job = Box::pin(pool.dispatch(request()));
        pending(job.as_mut()).await;
        drop(workers);
        assert!(matches!(job.await, Err(PoolError::Busy)));

        let (pool, workers) = Pool::in_process(2, Duration::from_secs(5));
        let handles = (0..2)
            .map(|_| {
                let worker = workers.register();
                std::thread::spawn(move || assert!(worker.receive().is_none()))
            })
            .collect::<Vec<_>>();
        drop(pool);
        for handle in handles {
            handle.join().unwrap();
        }
        assert!(workers.is_closed());
    }

    /// A socket path unique to one test, so parallel tests cannot collide.
    fn socket_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "phrust-pool-test-{}-{name}.sock",
            std::process::id()
        ))
    }

    async fn read_request(stream: &mut UnixStream) -> PhpRequest {
        let mut header = [0u8; HEADER_LEN];
        stream
            .read_exact(&mut header)
            .await
            .expect("request header");
        let mut payload = vec![0u8; payload_len(&header)];
        stream
            .read_exact(&mut payload)
            .await
            .expect("request payload");
        let Frame::Request(request) = decode(&payload).unwrap() else {
            panic!("expected request");
        };
        request
    }

    /// Accepts one connection, reads the request frame, answers with `frames`,
    /// and closes.
    async fn one_shot_child(listener: UnixListener, frames: Vec<Frame>) {
        let (mut stream, _) = listener.accept().await.expect("accept");
        stream.write_u8(phrust_proto::ACCEPTED).await.unwrap();
        read_request(&mut stream).await;
        for frame in &frames {
            stream
                .write_all(&encode(frame))
                .await
                .expect("response frame");
        }
    }

    #[tokio::test]
    async fn two_requests_share_a_socket_until_retirement() {
        let path = socket_path("reuse");
        let listener = UnixListener::bind(&path).unwrap();
        let pool = Pool::new(path.clone(), 1);
        let child = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // A second connect would fail, even if it sent no work.
            drop(listener);
            stream.write_u8(phrust_proto::ACCEPTED).await.unwrap();
            for exiting in [false, true] {
                let request = read_request(&mut stream).await;
                let mut wire = phrust_proto::encode_response(200, vec![], request.body, exiting);
                if !exiting {
                    wire.push(phrust_proto::ACCEPTED);
                }
                stream.write_all(&wire).await.unwrap();
            }
        });
        for body in [b"first".to_vec(), vec![0x81; 8192]] {
            let mut req = request();
            req.body = body.clone();
            assert_eq!(pool.dispatch(req).await.unwrap().body, body);
        }
        child.await.unwrap();
        assert!(pool.idle.sockets.lock().unwrap().is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn idle_child_must_be_alive_and_have_requested_more_work() {
        let idle = Idle::default();
        let (not_ready, mut child) = UnixStream::pair().unwrap();
        idle.put(not_ready);
        assert!(idle.take_ready().is_none());
        assert_eq!(child.read(&mut [0]).await.unwrap(), 0);

        let (stale, mut child) = UnixStream::pair().unwrap();
        child.write_u8(phrust_proto::ACCEPTED).await.unwrap();
        drop(child);
        stale.readable().await.unwrap();
        idle.put(stale);
        assert!(idle.take_ready().is_none());
    }

    #[tokio::test]
    async fn a_returned_child_can_serve_a_waiter_during_recycling() {
        let path = socket_path("waiting");
        let listener = UnixListener::bind(&path).unwrap();
        let pool = Pool::new(path.clone(), 2);
        let (idle, mut child) = UnixStream::pair().unwrap();
        let recycling = async {
            let (mut pending, _) = listener.accept().await.unwrap();
            child.write_u8(phrust_proto::ACCEPTED).await.unwrap();
            idle.readable().await.unwrap();
            pool.idle.put(idle);
            // The abandoned connection must never have received a request.
            assert_eq!(pending.read(&mut [0]).await.unwrap(), 0);
            assert_eq!(read_request(&mut child).await, request());
            child
                .write_all(&phrust_proto::encode_response(201, vec![], vec![], true))
                .await
                .unwrap();
        };
        let (response, ()) = tokio::join!(pool.dispatch(request()), recycling);
        assert_eq!(response.unwrap().status, 201);
        std::fs::remove_file(path).unwrap();
    }

    async fn dispatch_against(
        name: &str,
        frames: Vec<Frame>,
    ) -> (Pool, Result<PhpResponse, PoolError>) {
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
        let (pool, result) = dispatch_against("fatal", vec![Frame::Fatal("boom".to_owned())]).await;
        assert!(matches!(result, Err(PoolError::Fatal(_))));
        assert_eq!(
            pool.failed(),
            1,
            "a fatal is a dispatch that produced no response"
        );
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
                Frame::ResponseHead {
                    status: 200,
                    headers: Vec::new(),
                },
                Frame::ResponseChunk(b"hello".to_vec()),
                Frame::ResponseEnd {
                    child_exiting: false,
                },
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
