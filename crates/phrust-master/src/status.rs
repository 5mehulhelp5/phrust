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
use std::net::SocketAddr;
use std::sync::Arc;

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
    /// How many times the zygote has been restarted since the master started.
    pub zygote_restarts: Arc<std::sync::atomic::AtomicU64>,
}

/// Serves health and metrics until the process stops.
pub async fn serve(listen: SocketAddr, status: Status) -> Result<(), crate::MasterError> {
    let listener = TcpListener::bind(listen).await?;
    tracing::info!(%listen, "status listening");

    loop {
        let (stream, _) = listener.accept().await?;
        let status = status.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request| respond(request, status.clone()));
            if let Err(error) = hyper::server::conn::http1::Builder::new()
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
            let ready = status.pool.children() > 0;
            if ready {
                Some(("text/plain; charset=utf-8", "ready\n".to_owned()))
            } else {
                return Ok(Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .header("content-type", "text/plain; charset=utf-8")
                    .body(Full::new(Bytes::from("no children\n")))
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
    out.push_str(
        "# HELP phrust_pool_busy Children currently serving a request. Equal to \
         children means the pool is saturated and further requests are waiting.\n",
    );
    out.push_str("# TYPE phrust_pool_busy gauge\n");
    out.push_str("# HELP phrust_requests_total Requests dispatched to a pool.\n");
    out.push_str("# TYPE phrust_requests_total counter\n");
    out.push_str("# HELP phrust_request_failures_total Dispatches that did not produce a response.\n");
    out.push_str("# TYPE phrust_request_failures_total counter\n");

    let mut pool_line = |name: &str, pool: &Pool| {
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
    out.push_str(&format!(
        "phrust_zygote_restarts_total {}\n",
        status
            .zygote_restarts
            .load(std::sync::atomic::Ordering::Relaxed)
    ));

    out
}
