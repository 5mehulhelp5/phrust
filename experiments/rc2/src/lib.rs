//! Loopback-only ZTS worker experiment. Opt in with the amphp feature.
use phrust_master::{LocalReply, LocalWorker, LocalWorkers, Pool, Site};
use phrust_php::{Interpreter, WorkerThread};
use phrust_proto::PhpRequest;
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::IntoRawFd;
use std::path::Path;
use std::time::Duration;

#[repr(C)]
struct Bytes {
    ptr: *const u8,
    len: usize,
}

impl Bytes {
    fn new(b: &[u8]) -> Self {
        Self {
            ptr: b.as_ptr(),
            len: b.len(),
        }
    }
}

#[repr(C)]
struct Header {
    name: Bytes,
    value: Bytes,
}

#[repr(C)]
struct Snapshot {
    method: Bytes,
    path: Bytes,
    query: Bytes,
    peer: Bytes,
    body: Bytes,
    headers: *const Header,
    count: usize,
}

struct Dispatcher {
    source: LocalWorkers,
    worker: LocalWorker,
    slots: usize,
    sequence: i64,
    replies: HashMap<i64, LocalReply>,
    // Only the C copy step may access these buffers. No Zend allocation occurs
    // while Rust is on the call stack. A fatal bailout drops them on teardown.
    copying: Option<PhpRequest>,
    headers: Vec<Header>,
}

thread_local! {
    static DISPATCH: RefCell<Option<Dispatcher>> = const { RefCell::new(None) };
}

// Ownership of the reader moves to a PHP stream. Only the optional AMPHP
// scheduler subscribes. There is no thread shuttling requests over this fd.
#[unsafe(no_mangle)]
extern "C" fn lab_notifications() -> i32 {
    DISPATCH.with_borrow(|state| {
        state
            .as_ref()
            .and_then(|d| d.worker.notification_stream().ok())
            .map_or(-1, IntoRawFd::into_raw_fd)
    })
}

// Return >0 for a request, 0 for a tick, -1 for EOF, -2 for misuse, -3 for a 413.
// SAFETY: bridge.c supplies a writable, aligned Snapshot for this invocation.
#[unsafe(no_mangle)]
unsafe extern "C" fn lab_dequeue(micros: i64, out: *mut Snapshot) -> i64 {
    DISPATCH.with_borrow_mut(|state| {
        let Some(d) = state else { return -2 };
        if d.copying.is_some() || d.replies.len() >= d.slots {
            return -2;
        }
        let job = if micros < 0 {
            d.worker.receive()
        } else {
            d.worker
                .receive_timeout(Duration::from_micros(micros as u64))
        };
        let Some((req, reply)) = job else {
            return if d.source.is_closed() { -1 } else { 0 };
        };
        // Small bounded requests only. A real integration must budget input
        // bytes across the whole lifetime of every suspended Fiber.
        if req.body.len() > 64 * 1024 {
            reply.respond(413, vec![], Vec::new());
            return -3;
        }
        let Some(id) = d.sequence.checked_add(1) else {
            return -2;
        };
        d.sequence = id;
        d.replies.insert(id, reply);
        let req = d.copying.insert(req);
        d.headers.clear();
        d.headers.extend(req.headers.iter().map(|(k, v)| Header {
            name: Bytes::new(k.as_bytes()),
            value: Bytes::new(v.as_bytes()),
        }));
        // SAFETY: all referenced storage is pinned in this thread's Dispatcher
        // until lab_copied. A second dequeue is refused during that interval.
        unsafe {
            out.write(Snapshot {
                method: Bytes::new(req.method.as_bytes()),
                path: Bytes::new(req.uri.as_bytes()),
                query: Bytes::new(req.query.as_bytes()),
                peer: Bytes::new(req.remote_addr.as_bytes()),
                body: Bytes::new(&req.body),
                headers: d.headers.as_ptr(),
                count: d.headers.len(),
            });
        }
        id
    })
}

#[unsafe(no_mangle)]
extern "C" fn lab_copied() {
    DISPATCH.with_borrow_mut(|state| {
        if let Some(d) = state {
            d.headers.clear();
            d.copying = None;
        }
    })
}

// SAFETY: the PHP string in bridge.c remains live until the call returns.
#[unsafe(no_mangle)]
unsafe extern "C" fn lab_complete(id: i64, status: i64, ptr: *const u8, len: usize) -> bool {
    DISPATCH.with_borrow_mut(|state| {
        let Some(d) = state else { return false };
        let Some(reply) = d.replies.remove(&id) else {
            return false;
        };
        // SAFETY: bridge.c bounds len and passes ZSTR_VAL, also for empty strings.
        let body = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        reply.respond(
            status as u16,
            vec![("Content-Type".into(), "application/json".into())],
            body,
        );
        true
    })
}

unsafe extern "C" {
    fn lab_register();
}

fn run_php(
    engine: &'static Interpreter,
    source: LocalWorkers,
    slots: usize,
    script: &Path,
) -> Result<(), String> {
    // Drop the request on its owning ZTS thread before detaching.
    let _attachment = WorkerThread::attach().map_err(|e| e.to_string())?;
    let mut request = engine.begin_request().map_err(|e| e.to_string())?;
    DISPATCH.set(Some(Dispatcher {
        worker: source.register(),
        source: source.clone(),
        slots,
        sequence: 0,
        replies: HashMap::with_capacity(slots),
        copying: None,
        headers: vec![],
    }));
    let output = request.execute(script);
    // Release all pending permits even if PHP aborts the scheduler.
    DISPATCH.take();
    if !output.map_err(|e| e.to_string())?.is_empty() {
        return Err("unexpected SAPI output".to_owned());
    }
    if !source.is_closed() {
        return Err("PHP scheduler quit before drain".to_owned());
    }
    Ok(())
}

#[unsafe(no_mangle)]
extern "C" fn lab_slots() -> usize {
    DISPATCH.with_borrow(|d| d.as_ref().map_or(0, |d| d.slots))
}

pub struct Options {
    pub listen: std::net::SocketAddr,
    pub script: std::path::PathBuf,
    pub threads: usize,
    pub slots: usize,
    pub ini: String,
    pub timeout: Duration,
    pub grace: Duration,
}

pub fn serve(options: Options, runtime: tokio::runtime::Runtime, site: Site) -> Result<(), String> {
    let Options {
        listen,
        threads,
        slots,
        script,
        ini,
        timeout,
        grace,
    } = options;
    if !phrust_php::is_zts() {
        return Err("AMPHP requires thread-safe PHP".into());
    }
    if !listen.ip().is_loopback() || !(1..=32).contains(&slots) {
        return Err("Expected loopback and 1..=32 slots".into());
    }
    let script = script
        .canonicalize()
        .map_err(|e| format!("worker script: {e}"))?;
    if !script.is_file() {
        return Err("worker script must be a regular file".into());
    }
    let capacity = threads
        .checked_mul(slots)
        .filter(|&n| Pool::supports_concurrency(n))
        .ok_or("invalid worker count or total slot capacity")?;
    // The entire scheduler lives in one PHP request, including idle time.
    // PHP's execution timer would kill all slots together. The HTTP server
    // tracks the deadline of each exchange independently.
    let ini = format!(
        "{ini}\nmax_execution_time=0\nsession.auto_start=0\n\
               disable_functions=session_start,session_register_shutdown,session_set_save_handler,header,setcookie,setrawcookie\n"
    );
    // SAFETY: single PHP owner, before boot. The C table has static storage.
    unsafe { lab_register() };
    let engine = Interpreter::boot(&ini).map_err(|e| e.to_string())?;
    let (pool, workers) = Pool::in_process(capacity, timeout);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut handles = Vec::new();
    let mut startup_error = None;
    for index in 0..threads {
        let worker = workers.clone();
        let script = script.clone();
        let tx = tx.clone();
        let handle = std::thread::Builder::new()
            .name(format!("phrust-amp-{index}"))
            .stack_size(8 << 20)
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_php(engine, worker, slots, &script)
                }))
                .unwrap_or_else(|_| Err("PHP thread panicked".into()));
                if let Err(error) = &result {
                    let _ = tx.send(format!("worker {index}: {error}"));
                }
                result
            });
        match handle {
            Ok(thread) => handles.push(thread),
            Err(error) => {
                startup_error = Some(format!("starting PHP worker {index}: {error}"));
                break;
            }
        }
    }
    drop(tx);
    drop(workers);
    let result = if let Some(error) = startup_error {
        drop(pool);
        Err(error)
    } else {
        runtime.block_on(async {
            tokio::select! {
                biased;
                result = phrust_master::serve(
                    listen, pool, None, vec![], site, grace
                ) => result.map_err(|e| e.to_string()),
                error = rx.recv() => Err(error.unwrap_or_else(|| "all PHP workers stopped".into())),
            }
        })
    };
    // Dropping the server closes the queue and signals all parked loops.
    runtime.shutdown_background();
    let until = std::time::Instant::now() + Duration::from_secs(2);
    while handles.iter().any(|h| !h.is_finished()) {
        if std::time::Instant::now() >= until {
            // The caller must exit without tearing down PHP below a live ZTS thread.
            return Err("PHP workers did not drain".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut result = result;
    for thread in handles {
        result = result.and(
            thread
                .join()
                .unwrap_or_else(|_| Err("PHP thread panicked".into())),
        );
    }
    phrust_php::shutdown();
    result
}
