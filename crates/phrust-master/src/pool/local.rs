//! The HTTP side reserves output space before enqueueing. At most
//! `children + 4` requests can hold full reservations. PHP threads take
//! work in FIFO order and sleep only when there is no work.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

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
}

#[derive(Debug, Default)]
struct Queue {
    state: Mutex<State>,
    ready: Condvar,
}

impl Queue {
    fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        let abandoned = std::mem::take(&mut state.jobs);
        drop(state);
        self.ready.notify_all();
        drop(abandoned);
    }

    fn push(&self, job: Job) -> Result<(), PoolError> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(PoolError::Busy);
        }
        state.jobs.push_back(job);
        drop(state);
        self.ready.notify_one();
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
        LocalWorker(self.0.clone())
    }

    /// The HTTP runtime has stopped and no more work will arrive.
    pub fn is_closed(&self) -> bool {
        self.0.queue.state.lock().unwrap().closed
    }
}

/// Registration lasts until the worker script exits or fails.
pub struct LocalWorker(Arc<Workers>);

impl Drop for LocalWorker {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::Relaxed);
    }
}

impl LocalWorker {
    /// Called on the dedicated PHP thread after finishing the previous reply.
    pub fn receive(&self) -> Option<(PhpRequest, LocalReply)> {
        let queue = &self.0.queue;
        let mut state = queue.state.lock().unwrap();
        loop {
            state = queue
                .ready
                .wait_while(state, |s| s.jobs.is_empty() && !s.closed)
                .unwrap();
            if state.closed {
                return None;
            }
            // Dequeue and commit under the same lock as forced shutdown.
            // Each configured thread finishes its previous reply first, so
            // it always has a permit. An excess caller cannot consume a job.
            let permit = self.0.permits.clone().try_acquire_owned().ok()?;
            let job = state.jobs.pop_front()?;
            let now = Instant::now();
            if now >= job.deadline || job.started.send(now).is_err() {
                continue;
            }
            self.0.dispatched.fetch_add(1, Ordering::Relaxed);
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
