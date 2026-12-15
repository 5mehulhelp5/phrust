//! Dedicated PHP threads share the HTTP process. Only owned request and
//! response data crosses threads. PHP pointers stay on their original thread.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use phrust_master::{LocalWorkers, Pool, Site, Status};
use phrust_php::{HttpRequest, Interpreter, WorkerThread};
use tokio::runtime::Runtime;

use crate::config::Config;

struct Worker {
    script: String,
    handler: PathBuf,
    limit: u32,
    timeout: u32,
}

impl Worker {
    fn run(&self, workers: &LocalWorkers) -> Result<(), String> {
        let mut thread = WorkerThread::attach().map_err(|e| e.to_string())?;
        while !workers.is_closed() {
            let handler = self.handler.clone();
            let limit = self.limit;
            let timeout = self.timeout;
            let source = workers.clone();
            let mut registration = None;
            let served = Rc::new(Cell::new(0_u32));
            let count = served.clone();
            let pending = Rc::new(RefCell::new(None));
            let outgoing = pending.clone();
            let result = thread.run_http(
                &self.script,
                move |format| {
                    if limit != 0 && count.get() >= limit {
                        return None;
                    }
                    let worker = registration.get_or_insert_with(|| source.register());
                    let (req, reply) = worker.receive()?;
                    phrust_php::arm_worker_deadline(timeout);
                    pending.replace(Some(reply));
                    count.set(count.get().saturating_add(1));
                    let http = HttpRequest {
                        method: req.method,
                        uri: req.uri,
                        query: req.query,
                        headers: req.headers,
                        body: req.body,
                        remote_addr: req.remote_addr,
                        script_name: req.script_name,
                        path_info: req.path_info,
                    };
                    http.into_worker_request(&handler, format).ok()
                },
                move |parts| {
                    if let Some(reply) = outgoing.take() {
                        reply.respond(parts.status, parts.headers, parts.body);
                    }
                },
            );
            if workers.is_closed() {
                break;
            }
            if served.get() == 0 {
                return Err(match result {
                    Err(error) => format!("PHP worker startup failed: {error}"),
                    Ok(()) => "worker returned without entering the request loop".into(),
                });
            }
            if let Err(error) = result {
                tracing::warn!(%error, "restarting PHP worker after failure");
            }
        }
        Ok(())
    }
}

pub(super) fn serve(
    settings: &Config,
    runtime: Runtime,
    site: Site,
    handler: PathBuf,
    status_listener: Option<tokio::net::TcpListener>,
) -> Result<(), String> {
    if !phrust_php::is_zts() {
        return Err(
            "PHP ZTS is required. Build with a thread-safe libphp and its php-config".into(),
        );
    }
    let script = settings
        .php
        .worker
        .as_ref()
        .expect("validated worker")
        .canonicalize()
        .map_err(|e| format!("worker script: {e}"))?;
    let worker = Arc::new(Worker {
        script: script
            .into_os_string()
            .into_string()
            .map_err(|_| "worker path is not UTF-8")?,
        handler: handler
            .canonicalize()
            .map_err(|e| format!("handler script: {e}"))?,
        limit: settings.pool.requests_per_child(),
        timeout: settings.server.request_timeout,
    });

    Interpreter::boot_with_ini_file(&settings.php.ini, settings.php.ini_file.as_deref())
        .map_err(|e| e.to_string())?;
    let threads = settings.pool.children;
    let (pool, workers) = Pool::in_process(
        threads,
        Duration::from_secs(settings.server.request_timeout.into()),
    );
    pool.set_deadline_probe(phrust_php::poll_worker_deadlines);
    let (fail, mut errors) = tokio::sync::mpsc::unbounded_channel();
    let mut handles = Vec::new();
    for index in 0..threads {
        let worker = worker.clone();
        let source = workers.clone();
        let report = fail.clone();
        let handle = thread::Builder::new()
            .name(format!("phrust-php-{index}"))
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                if let Err(error) = worker.run(&source) {
                    let _ = report.send(error);
                }
            })
            .map_err(|e| format!("starting PHP thread: {e}"))?;
        handles.push(handle);
    }
    drop(workers);
    drop(fail);

    if let Some(listener) = status_listener {
        let status = Status {
            pool: pool.clone(),
            named: Vec::new(),
            zygote_restarts: Vec::new(),
        };
        runtime.spawn(async move {
            if let Err(error) = phrust_master::serve_status_listener(listener, status).await {
                tracing::error!(%error, "status listener stopped");
            }
        });
    }

    tracing::info!(threads, "serving with in-process PHP workers");
    let grace = Duration::from_secs(settings.server.shutdown_grace);
    let monitored = Arc::downgrade(&pool);
    let result = runtime.block_on(async {
        let stalled = async {
            let mut last_live = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let Some(pool) = monitored.upgrade() else { break "PHP pool closed"; };
                let overdue = pool.overdue();
                let live = pool.live();
                if live > overdue {
                    last_live = Instant::now();
                } else if live > 0 && last_live.elapsed() >= Duration::from_secs(30) {
                    break "all PHP workers remain over deadline";
                } else if last_live.elapsed() >= Duration::from_secs(120) {
                    break "no PHP worker reached the request loop";
                }
            }
        };
        tokio::select! {
            result = phrust_master::serve(settings.server.listen, pool, None, vec![], site, grace) => result.map_err(|e| e.to_string()),
            error = errors.recv() => Err(error.unwrap_or_else(|| "all PHP threads stopped".into())),
            reason = stalled => Err(reason.into()),
        }
    });
    // The last Pool drops with the HTTP and status tasks. This closes the
    // shared queue, so their PHP loops can terminate normally.
    runtime.shutdown_background();
    let until = Instant::now() + Duration::from_secs(1);
    while handles.iter().any(|h| !h.is_finished()) {
        if Instant::now() >= until {
            return result.and(Err(
                "PHP threads still active after drain, terminating the process".into(),
            ));
        }
        thread::sleep(Duration::from_millis(5));
    }
    for handle in handles {
        handle.join().map_err(|_| "PHP worker thread panicked")?;
    }
    phrust_php::shutdown();
    result
}
