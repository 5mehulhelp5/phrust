//! The HTTP side reserves output space before enqueueing. At most
//! `children + 4` requests can hold full reservations. PHP threads take
//! work in FIFO order and sleep only when there is no work.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
#[cfg(feature = "queue-notifications")]
use std::{io::Write, os::unix::net::UnixStream, sync::OnceLock};

use phrust_proto::PhpRequest;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::{Instant, timeout_at};

use super::{Backend, MAX_OUTPUT, PhpResponse, Pool, PoolError};

#[derive(Debug)]
struct Job {
    request: PhpRequest,
    allocation: OwnedSemaphorePermit,
    deadline: Instant,
    started: oneshot::Sender<Instant>,
    response: oneshot::Sender<Result<PhpResponse, PoolError>>,
}

#[derive(Debug, Default)]
struct State {
    jobs: VecDeque<Job>,
    closed: bool,
    #[cfg(feature = "queue-notifications")]
    parked: VecDeque<Arc<UnixStream>>,
}

#[derive(Debug, Default)]
struct Queue {
    state: Mutex<State>,
    ready: Condvar,
}

impl Queue {
    // The byte is a hint, never a request. A full nonblocking stream already
    // has an unread wakeup. Always check the queue itself after draining it.
    #[cfg(feature = "queue-notifications")]
    fn signal_reader(mut writer: &UnixStream) {
        let _ = writer.write_all(&[1]);
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        let abandoned = std::mem::take(&mut state.jobs);
        #[cfg(feature = "queue-notifications")]
        let parked = std::mem::take(&mut state.parked);
        drop(state);
        self.ready.notify_all();
        #[cfg(feature = "queue-notifications")]
        for writer in parked {
            Self::signal_reader(&writer);
        }
        drop(abandoned);
    }

    fn push(&self, job: Job) -> Result<(), PoolError> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(PoolError::Busy);
        }
        state.jobs.push_back(job);
        #[cfg(feature = "queue-notifications")]
        let wake = state.parked.pop_front();
        drop(state);
        self.ready.notify_one();
        #[cfg(feature = "queue-notifications")]
        if let Some(writer) = wake {
            Self::signal_reader(&writer);
        }
        Ok(())
    }
}

/// Closing the receiver and sending the start time race atomically.
/// A successful send commits the request to PHP. Otherwise even a job
/// already taken off the queue must be discarded.
struct Pickup<'a> {
    queue: &'a Queue,
    started: oneshot::Receiver<Instant>,
    pending: bool,
}

impl Pickup<'_> {
    async fn wait(mut self, deadline: Instant) -> Result<Instant, PoolError> {
        let start = match timeout_at(deadline, &mut self.started).await {
            Ok(Ok(start)) => start,
            Ok(Err(_)) => return Err(PoolError::Busy),
            Err(_) => {
                // A worker might have claimed the job while the timer fired.
                self.started.close();
                self.started.try_recv().map_err(|_| PoolError::Busy)?
            }
        };
        self.pending = false;
        Ok(start)
    }
}

impl Drop for Pickup<'_> {
    fn drop(&mut self) {
        if self.pending {
            self.started.close();
            // Cancelled HTTP futures must release the queued body and
            // output reservation even if all workers are stalled.
            self.queue
                .state
                .lock()
                .unwrap()
                .jobs
                .retain(|job| !job.started.is_closed());
        }
    }
}

#[derive(Debug)]
pub(super) struct Dispatch(Arc<Queue>);

impl Drop for Dispatch {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct Workers {
    queue: Arc<Queue>,
    permits: Arc<Semaphore>,
    live: Arc<AtomicUsize>,
    dispatched: Arc<AtomicU64>,
}

impl Drop for Workers {
    fn drop(&mut self) {
        // No more threads can register. Release HTTP waiters immediately.
        self.queue.close();
    }
}

/// Registration handle for dedicated PHP threads.
#[derive(Clone)]
pub struct LocalWorkers(Arc<Workers>);

impl LocalWorkers {
    /// Called only once the PHP script has reached its request loop.
    pub fn register(&self) -> LocalWorker {
        self.0.live.fetch_add(1, Ordering::Relaxed);
        LocalWorker {
            workers: self.0.clone(),
            #[cfg(feature = "queue-notifications")]
            notify: OnceLock::new(),
        }
    }

    /// The HTTP runtime has stopped and no more work will arrive.
    pub fn is_closed(&self) -> bool {
        self.0.queue.state.lock().unwrap().closed
    }
}

/// Registration lasts until the worker script exits or fails.
pub struct LocalWorker {
    workers: Arc<Workers>,
    #[cfg(feature = "queue-notifications")]
    notify: OnceLock<Arc<UnixStream>>,
}

impl Drop for LocalWorker {
    fn drop(&mut self) {
        #[cfg(feature = "queue-notifications")]
        if let Some(writer) = self.notify.get() {
            self.workers
                .queue
                .state
                .lock()
                .unwrap()
                .parked
                .retain(|w| !Arc::ptr_eq(w, writer));
        }
        self.workers.live.fetch_sub(1, Ordering::Relaxed);
    }
}

impl LocalWorker {
    /// Each event loop owns one stream. Exhausting a nonblocking poll arms
    /// that stream once. Admission wakes the oldest waiting loop. A full
    /// worker polls again when a reply completes, without needing a signal.
    #[cfg(feature = "queue-notifications")]
    pub fn notification_stream(&self) -> std::io::Result<UnixStream> {
        let (reader, writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let writer = Arc::new(writer);
        let mut state = self.workers.queue.state.lock().unwrap();
        self.notify.set(writer.clone()).map_err(|_| {
            std::io::Error::other("this worker already has a queue notification stream")
        })?;
        if state.closed || !state.jobs.is_empty() {
            Queue::signal_reader(&writer);
        } else {
            state.parked.push_back(writer);
        }
        Ok(reader)
    }

    /// Called on the dedicated PHP thread after finishing the previous reply.
    pub fn receive(&self) -> Option<(PhpRequest, LocalReply)> {
        self.receive_until(None)
    }

    /// Wait at most this long for another job. This lets a cooperative
    /// scheduler service suspended work even if no more HTTP traffic arrives.
    /// A zero timeout tries the queue once. None also covers closure and
    /// exhausted capacity. The caller can distinguish closure via LocalWorkers.
    /// Timeouts outside the clock's range return None immediately.
    pub fn receive_timeout(&self, timeout: Duration) -> Option<(PhpRequest, LocalReply)> {
        let deadline = std::time::Instant::now().checked_add(timeout)?;
        self.receive_until(Some(deadline))
    }

    fn receive_until(&self, until: Option<std::time::Instant>) -> Option<(PhpRequest, LocalReply)> {
        let queue = &self.workers.queue;
        let mut state = queue.state.lock().unwrap();
        // A completing Fiber can poll before its notification arrives.
        // Remove a previous subscription before it claims work. Both this
        // and parking an empty worker are atomic with enqueue and closure.
        #[cfg(feature = "queue-notifications")]
        if let Some(writer) = self.notify.get() {
            state.parked.retain(|w| !Arc::ptr_eq(w, writer));
        }
        loop {
            while state.jobs.is_empty() && !state.closed {
                state = match until {
                    None => queue.ready.wait(state).unwrap(),
                    Some(end) => {
                        let Some(remaining) = end.checked_duration_since(std::time::Instant::now())
                        else {
                            #[cfg(feature = "queue-notifications")]
                            if let Some(writer) = self.notify.get() {
                                state.parked.push_back(writer.clone());
                            }
                            return None;
                        };
                        queue.ready.wait_timeout(state, remaining).unwrap().0
                    }
                };
            }
            if state.closed {
                return None;
            }
            // Dequeue and commit under the same lock as forced shutdown.
            // Each outstanding reply owns a permit, including any suspended
            // work in a cooperative scheduler. Never consume a job without one.
            let permit = self.workers.permits.clone().try_acquire_owned().ok()?;
            let job = state.jobs.pop_front()?;
            let now = Instant::now();
            if now >= job.deadline || job.started.send(now).is_err() {
                continue;
            }
            self.workers.dispatched.fetch_add(1, Ordering::Relaxed);
            return Some((
                job.request,
                LocalReply {
                    response: job.response,
                    allocation: job.allocation,
                    _permit: permit,
                },
            ));
        }
    }
}

/// A single response. The PHP thread owns the slot and the output budget
/// even if the HTTP task times out or its client disconnects.
pub struct LocalReply {
    response: oneshot::Sender<Result<PhpResponse, PoolError>>,
    allocation: OwnedSemaphorePermit,
    _permit: OwnedSemaphorePermit,
}

impl LocalReply {
    /// Move the application's output back into the HTTP task.
    pub fn respond(self, status: u16, headers: Vec<(String, String)>, body: Vec<u8>) {
        let response = if body.len() > MAX_OUTPUT {
            Err(PoolError::TooLarge)
        } else {
            Ok(PhpResponse {
                status,
                headers,
                body,
                allocation: self.allocation,
            })
        };
        let _ = self.response.send(response);
    }
}

impl Pool {
    /// Create a pool in which requests and responses never go over a socket.
    pub fn in_process(concurrency: usize, request_timeout: Duration) -> (Arc<Self>, LocalWorkers) {
        let queue = Arc::new(Queue::default());
        let mut pool = Self::with_backend(Backend::InProcess(Dispatch(queue.clone())), concurrency);
        pool.exchange_timeout = request_timeout;
        let workers = LocalWorkers(Arc::new(Workers {
            queue,
            permits: pool.permits.clone(),
            live: pool.live.clone(),
            dispatched: pool.dispatched.clone(),
        }));
        (Arc::new(pool), workers)
    }

    /// Called only when the grace period expires. During normal drain
    /// accepted HTTP requests can still finish waiting for a worker.
    pub(crate) fn cancel_queued(&self) {
        if let Backend::InProcess(local) = &self.backend {
            self.outputs.close();
            local.0.close();
        }
    }

    pub(super) async fn dispatch_local(
        &self,
        local: &Dispatch,
        request: PhpRequest,
        allocation: OwnedSemaphorePermit,
        deadline: Instant,
        waiting: super::Waiting<'_>,
    ) -> Result<PhpResponse, PoolError> {
        let (response, received) = oneshot::channel();
        let (started, accepted) = oneshot::channel();
        local.0.push(Job {
            request,
            allocation,
            deadline,
            started,
            response,
        })?;
        let pickup = Pickup {
            queue: &local.0,
            started: accepted,
            pending: true,
        };
        let start = pickup.wait(deadline).await?;
        drop(waiting);
        let result = match timeout_at(start + self.exchange_timeout, received).await {
            Err(_) => Err(PoolError::Timeout),
            Ok(_) if Instant::now() >= start + self.exchange_timeout => Err(PoolError::Timeout),
            Ok(Err(_)) => Err(PoolError::Io(std::io::ErrorKind::UnexpectedEof.into())),
            Ok(Ok(response)) => response,
        };
        if result.is_err() {
            self.failed.fetch_add(1, Ordering::Relaxed);
        }
        result
    }
}
