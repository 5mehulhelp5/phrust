//! Health and metrics, on their own listener.
//!
//! A resident server that cannot report its queue depth cannot be operated. The
//! number matters because nothing else can see it: a request that waited four
//! seconds for a free child looks instantaneous from inside PHP, because by the
//! time the application runs the waiting is over. Only the server knows.
//!
//! On a separate listener rather than a path under the application's own URL
//! space, for two reasons. An application owns its paths, and a server that
//! claims `/metrics` will one day collide with one that means something else.
//! And the alternative — serving it on the main listener and filtering by source
//! address — is a documented way to take a cluster down: block the path outright
//! and every replica's health check starts returning 404, so the balancer marks
//! every upstream unhealthy and answers 503 with healthy replicas behind it.
//!
//! Bind it somewhere only the operator can reach. It is not authenticated,
//! because a status endpoint that needs credentials is one that gets scraped
//! with credentials in a config file.

use std::convert::Infallible;
use std::fmt::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

use crate::pool::Pool;

/// The pools a status listener reports on.
#[derive(Clone)]
pub struct Status {
    /// The default pool every unrouted request reaches.
    pub pool: Arc<Pool>,
    /// Additional pools, each with the name it is known by in configuration.
    pub named: Vec<(String, Arc<Pool>)>,
    /// Restart counts since the master started, one per supervised zygote,
    /// named like the pools.
    ///
    /// One entry per zygote rather than one number, because every pool has its
    /// own zygote and any of them can crash-loop. A counter fed by only the
    /// default pool sits at zero while a route pool's application dies over and
    /// over — which is exactly the failure the metric exists to surface.
    pub zygote_restarts: Vec<(String, Arc<std::sync::atomic::AtomicU64>)>,
}

/// Serves health and metrics until the process stops.
pub async fn serve(listen: SocketAddr, status: Status) -> Result<(), crate::MasterError> {
    serve_listener(TcpListener::bind(listen).await?, status).await
}

/// Serve an already bound endpoint so startup can report bind failures.
pub async fn serve_listener(
    listener: TcpListener,
    status: Status,
) -> Result<(), crate::MasterError> {
    let listen = listener.local_addr()?;
    let connections = Arc::new(tokio::sync::Semaphore::new(128));
    tracing::info!(%listen, "status listening");

    loop {
        let permit = connections
            .clone()
            .acquire_owned()
            .await
            .expect("open semaphore");
        let (stream, _) = listener.accept().await?;
        let status = status.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let service = service_fn(move |request| respond(request, status.clone()));
            if let Err(error) = hyper::server::conn::http1::Builder::new()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(std::time::Duration::from_secs(10))
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                tracing::debug!(%error, "status connection ended");
            }
        });
    }
}

async fn respond(
    request: Request<hyper::body::Incoming>,
    status: Status,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let body = match request.uri().path() {
        // Liveness. The master is answering, which is all this claims.
        "/health" => Some(("text/plain; charset=utf-8", "ok\n".to_owned())),
        // Readiness is a stronger claim than liveness: at least one child must
        // be able to take a request. A pool with every child busy is still
        // ready — saturated is not broken — but a pool with no children is not.
        "/ready" => {
            let ready = status.pool.ready() && status.named.iter().all(|(_, pool)| pool.ready());
            if ready {
                Some(("text/plain; charset=utf-8", "ready\n".to_owned()))
            } else {
                return Ok(Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .header("content-type", "text/plain; charset=utf-8")
                    .body(Full::new(Bytes::from("not ready\n")))
                    .expect("response is well formed"));
            }
        }
        "/metrics" => Some(("text/plain; version=0.0.4; charset=utf-8", metrics(&status))),
        _ => None,
    };

    Ok(match body {
        Some((content_type, text)) => Response::builder()
            .status(StatusCode::OK)
            .header("content-type", content_type)
            .body(Full::new(Bytes::from(text)))
            .expect("response is well formed"),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header("content-type", "text/plain; charset=utf-8")
            .body(Full::new(Bytes::from("try /health, /ready or /metrics\n")))
            .expect("response is well formed"),
    })
}

/// Renders the Prometheus text exposition format.
///
/// Every metric carries `HELP` and `TYPE`. A scraper will happily record a bare
/// number, and then nobody can say what it meant six months later.
fn metrics(status: &Status) -> String {
    let mut out = String::new();

    out.push_str("# HELP phrust_pool_children Children configured in a pool.\n");
    out.push_str("# TYPE phrust_pool_children gauge\n");
    out.push_str("# HELP phrust_pool_live Children that have entered their request loop.\n");
    out.push_str("# TYPE phrust_pool_live gauge\n");
    out.push_str(
        "# HELP phrust_pool_busy Children currently serving a request. Equal to \
         children means the pool is saturated and further requests are waiting.\n",
    );
    out.push_str("# TYPE phrust_pool_busy gauge\n");
    out.push_str("# HELP phrust_requests_total Requests dispatched to a pool.\n");
    out.push_str("# TYPE phrust_requests_total counter\n");
    out.push_str(
        "# HELP phrust_request_failures_total Dispatches that did not produce a response.\n",
    );
    out.push_str("# TYPE phrust_request_failures_total counter\n");

    for (metric, kind, description) in [
        (
            "pool_queued",
            "gauge",
            "Dispatches still waiting for pickup or output space.",
        ),
        (
            "pool_overdue",
            "gauge",
            "In-process workers past their execution deadline.",
        ),
        (
            "queue_rejections_total",
            "counter",
            "Dispatches rejected before pickup.",
        ),
        (
            "worker_timeouts_total",
            "counter",
            "Dispatches that exceeded the response deadline.",
        ),
        (
            "dispatch_seconds",
            "histogram",
            "Time from pool entry through reply or failure, including queue time.",
        ),
    ] {
        writeln!(
            out,
            "# HELP phrust_{metric} {description}\n# TYPE phrust_{metric} {kind}"
        )
        .unwrap();
    }
    let mut pool_line = |name: &str, pool: &Pool| {
        let name = escape_label(name);
        let stats = &pool.stats;
        let label = format!("pool=\"{name}\"");
        writeln!(
            out,
            "phrust_pool_queued{{{label}}} {}",
            stats.queued.load(Relaxed)
        )
        .unwrap();
        writeln!(out, "phrust_pool_overdue{{{label}}} {}", pool.overdue()).unwrap();
        writeln!(
            out,
            "phrust_queue_rejections_total{{{label}}} {}",
            stats.busy_errors.load(Relaxed)
        )
        .unwrap();
        writeln!(
            out,
            "phrust_worker_timeouts_total{{{label}}} {}",
            stats.timeouts.load(Relaxed)
        )
        .unwrap();
        let mut count = 0;
        for (index, bucket) in stats.latency.iter().enumerate() {
            count += bucket.load(Relaxed);
            let le = crate::pool::BOUNDS
                .get(index)
                .map(|&us| (us as f64 / 1e6).to_string())
                .unwrap_or_else(|| "+Inf".into());
            writeln!(
                out,
                "phrust_dispatch_seconds_bucket{{{label},le=\"{le}\"}} {count}"
            )
            .unwrap();
        }
        writeln!(out, "phrust_dispatch_seconds_count{{{label}}} {count}").unwrap();
        writeln!(
            out,
            "phrust_dispatch_seconds_sum{{{label}}} {}",
            stats.micros.load(Relaxed) as f64 / 1e6
        )
        .unwrap();
        out.push_str(&format!(
            "phrust_pool_live{{pool=\"{name}\"}} {}\n",
            pool.live()
        ));
        out.push_str(&format!(
            "phrust_pool_children{{pool=\"{name}\"}} {}\n",
            pool.children()
        ));
        out.push_str(&format!(
            "phrust_pool_busy{{pool=\"{name}\"}} {}\n",
            pool.busy()
        ));
        out.push_str(&format!(
            "phrust_requests_total{{pool=\"{name}\"}} {}\n",
            pool.dispatched()
        ));
        out.push_str(&format!(
            "phrust_request_failures_total{{pool=\"{name}\"}} {}\n",
            pool.failed()
        ));
    };
    pool_line("default", &status.pool);
    for (name, pool) in &status.named {
        pool_line(name, pool);
    }

    // Unlabelled duplicates of the default pool, so the common case scrapes
    // without a label selector and a dashboard built on it keeps working when a
    // second pool is added later.
    out.push_str(&format!(
        "phrust_pool_children {}\n",
        status.pool.children()
    ));
    out.push_str(&format!("phrust_pool_live {}\n", status.pool.live()));
    out.push_str(&format!("phrust_pool_busy {}\n", status.pool.busy()));
    out.push_str(&format!(
        "phrust_requests_total {}\n",
        status.pool.dispatched()
    ));

    out.push_str(
        "# HELP phrust_zygote_restarts_total Times a zygote died and was replaced. \
         Any value above zero means the application crashed.\n",
    );
    out.push_str("# TYPE phrust_zygote_restarts_total counter\n");
    let mut restarts_total = 0;
    for (name, restarts) in &status.zygote_restarts {
        let count = restarts.load(std::sync::atomic::Ordering::Relaxed);
        restarts_total += count;
        out.push_str(&format!(
            "phrust_zygote_restarts_total{{pool=\"{}\"}} {count}\n",
            escape_label(name)
        ));
    }
    // The unlabelled series is the sum, not the default pool: the documented
    // alert is `> 0` meaning "something crashed", and it must fire whichever
    // zygote is the one crashing.
    out.push_str(&format!("phrust_zygote_restarts_total {restarts_total}\n"));

    if let Some(tables) = phrust_store::usage() {
        for (metric, kind, description) in [
            (
                "limit_bytes",
                "gauge",
                "Configured memory budget or LMDB map size.",
            ),
            (
                "memory_bytes",
                "gauge",
                "Bytes charged against the memory table budget.",
            ),
            (
                "entries",
                "gauge",
                "Memory entries including uncollected expired keys.",
            ),
            (
                "evictions_total",
                "counter",
                "Cache entries removed by capacity policy.",
            ),
            (
                "lmdb_file_bytes",
                "gauge",
                "LMDB data file length including reusable pages.",
            ),
            (
                "grouped_writes_total",
                "counter",
                "LMDB writes committed with other writes.",
            ),
            (
                "rejected_sets_total",
                "counter",
                "Set operations rejected at capacity.",
            ),
        ] {
            writeln!(
                out,
                "# HELP phrust_store_{metric} {description}\n# TYPE phrust_store_{metric} {kind}"
            )
            .unwrap();
            for table in &tables {
                let value = match metric {
                    "limit_bytes" => Some(table.limit as u64),
                    "memory_bytes" => table.memory.map(|v| v.0 as u64),
                    "entries" => table.memory.map(|v| v.1 as u64),
                    "evictions_total" => table.memory.map(|v| v.2),
                    "lmdb_file_bytes" => table.file_bytes,
                    "grouped_writes_total" => table.grouped,
                    _ => table.rejected,
                };
                if let Some(value) = value {
                    writeln!(
                        out,
                        "phrust_store_{metric}{{table=\"{}\"}} {value}",
                        table.name
                    )
                    .unwrap();
                }
            }
        }
    }
    out
}

/// Escapes a string for use inside a Prometheus label value.
///
/// The text exposition format gives `\` , `"` and newline meaning inside a
/// label value. Anything else would make the line malformed, and Prometheus
/// drops the *whole scrape* over one malformed line — a monitoring blackout,
/// not a blemish. Route-pool names come from user configuration, so every name
/// passes through here.
fn escape_label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn pool() -> Arc<Pool> {
        Arc::new(Pool::new(std::path::PathBuf::from("/nonexistent.sock"), 2))
    }

    fn counter(value: u64) -> Arc<AtomicU64> {
        Arc::new(AtomicU64::new(value))
    }

    #[test]
    fn a_route_pool_crash_loop_is_visible_in_the_restart_metric() {
        // Regression: only the default pool's supervisor was wired in, so a
        // crash-looping route-pool zygote left the alerting counter at zero.
        let status = Status {
            pool: pool(),
            named: vec![("/rest/".to_owned(), pool())],
            zygote_restarts: vec![
                ("default".to_owned(), counter(0)),
                ("/rest/".to_owned(), counter(7)),
            ],
        };
        let out = metrics(&status);
        assert!(
            out.contains("phrust_zygote_restarts_total{pool=\"/rest/\"} 7"),
            "{out}"
        );
        assert!(
            out.contains("phrust_zygote_restarts_total{pool=\"default\"} 0"),
            "{out}"
        );
        assert!(
            out.contains("\nphrust_zygote_restarts_total 7\n"),
            "the unlabelled series must be the sum, so a `> 0` alert fires \
             whichever zygote crashed: {out}"
        );
    }

    #[test]
    fn a_hostile_pool_name_cannot_break_the_scrape() {
        // Prometheus drops an entire scrape over one malformed line, so an
        // unescaped quote in a route prefix would take every metric dark.
        let status = Status {
            pool: pool(),
            named: vec![("a\"b\\c\nd".to_owned(), pool())],
            zygote_restarts: vec![("a\"b\\c\nd".to_owned(), counter(1))],
        };
        let out = metrics(&status);
        assert!(
            out.contains("phrust_pool_children{pool=\"a\\\"b\\\\c\\nd\"} 2"),
            "{out}"
        );
        assert!(
            out.contains("phrust_zygote_restarts_total{pool=\"a\\\"b\\\\c\\nd\"} 1"),
            "{out}"
        );
    }
}
