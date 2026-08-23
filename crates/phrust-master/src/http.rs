//! HTTP/1 termination.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use phrust_proto::PhpRequest;
use tokio::net::TcpListener;

use crate::pool::Pool;
use phrust_routing::{Resolution, Routing, resolve};

/// What the server serves.
#[derive(Debug, Clone)]
pub struct Site {
    /// Document root. When absent, every request runs the child's fixed handler.
    pub docroot: Option<PathBuf>,
    /// Front controller filename, relative to the document root.
    pub index: String,
    /// How request paths are turned into scripts.
    pub routing: Routing,
}

/// Failures that stop the server.
#[derive(Debug, thiserror::Error)]
pub enum MasterError {
    /// The listening socket could not be bound or accepted on.
    #[error("listener: {0}")]
    Io(#[from] std::io::Error),
}

/// Serves HTTP/1 until the process is stopped.
pub async fn serve(
    listen: SocketAddr,
    pool: Arc<Pool>,
    fallback_pool: Option<Arc<Pool>>,
    route_pools: Vec<(String, Arc<Pool>)>,
    site: Site,
    shutdown_grace: std::time::Duration,
) -> Result<(), MasterError> {
    let listener = TcpListener::bind(listen).await?;
    tracing::info!(%listen, "phrust listening");

    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;

    // Everything that can be busy, so the drain below knows when it is done.
    let all_pools: Vec<Arc<Pool>> = std::iter::once(Arc::clone(&pool))
        .chain(fallback_pool.iter().cloned())
        .chain(route_pools.iter().map(|(_, p)| Arc::clone(p)))
        .collect();

    loop {
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => accepted?,
            _ = terminate.recv() => break,
            _ = interrupt.recv() => break,
        };
        let pool = Arc::clone(&pool);
        let fallback_pool = fallback_pool.clone();
        let route_pools = route_pools.clone();
        let site = site.clone();
        let remote_addr = peer.ip().to_string();
        tokio::spawn(async move {
            let service = service_fn(move |request| {
                handle(
                    request,
                    Arc::clone(&pool),
                    fallback_pool.clone(),
                    route_pools.clone(),
                    site.clone(),
                    remote_addr.clone(),
                )
            });
            if let Err(error) = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                tracing::debug!(%error, "connection closed");
            }
        });
    }

    drain(&all_pools, shutdown_grace).await;
    Ok(())
}

/// Waits for in-flight requests to finish, for at most `grace`.
///
/// The listener is closed by the time this runs, so nothing new can arrive;
/// this is only about what was already being served. A child holds a permit for
/// the whole time it serves, so a pool with no busy children has nothing left
/// in flight.
///
/// Bounded deliberately. An unbounded wait is how a stop fails to end: the
/// process releases its listener, drains most of the way, then sits on a couple
/// of long-lived connections. Nothing notices, because the port is free and the
/// replacement started cleanly — until the dead processes accumulate and the
/// host runs out of memory.
async fn drain(pools: &[Arc<Pool>], grace: std::time::Duration) {
    let busy = |pools: &[Arc<Pool>]| pools.iter().map(|pool| pool.busy()).sum::<usize>();

    let outstanding = busy(pools);
    if outstanding == 0 {
        tracing::info!("stopping; nothing in flight");
        return;
    }
    if grace.is_zero() {
        tracing::warn!(outstanding, "stopping immediately; in-flight requests dropped");
        return;
    }

    tracing::info!(
        outstanding,
        grace_seconds = grace.as_secs(),
        "stopping; letting in-flight requests finish"
    );
    let deadline = tokio::time::Instant::now() + grace;
    while tokio::time::Instant::now() < deadline {
        if busy(pools) == 0 {
            tracing::info!("drained");
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    // Say how many were abandoned and how long was allowed: an operator seeing
    // this needs to know whether to raise the grace or fix the slow path.
    tracing::warn!(
        outstanding = busy(pools),
        grace_seconds = grace.as_secs(),
        "grace period expired with requests still running; abandoning them"
    );
}

/// Whether `path` belongs to the route pool mounted at `prefix`.
///
/// Matched on segment boundaries, not raw bytes: `/rest` owns `/rest` and
/// `/rest/V1/orders` and does not own `/restaurant`. A raw `starts_with` would
/// send `/restaurant` to a worker frozen into the wrong application area,
/// which presents as a 404 with no other symptom. A prefix written with its
/// trailing slash, `/rest/`, behaves as it does in nginx: it owns everything
/// under the directory and not the bare `/rest`.
fn route_matches(path: &str, prefix: &str) -> bool {
    match path.strip_prefix(prefix) {
        None => false,
        Some(rest) => rest.is_empty() || prefix.ends_with('/') || rest.starts_with('/'),
    }
}

fn not_found() -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header("content-type", "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from_static(b"404 Not Found")))
        .expect("response is well formed")
}

async fn handle(
    request: Request<Incoming>,
    pool: Arc<Pool>,
    fallback_pool: Option<Arc<Pool>>,
    route_pools: Vec<(String, Arc<Pool>)>,
    site: Site,
    remote_addr: String,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let method = request.method().as_str().to_owned();
    let uri = request.uri().path().to_owned();
    // Kept because the PhpRequest below takes ownership of `uri`.
    let path_for_routing = uri.clone();

    // Decide what this path means before reading a body: a static file or a
    // refusal never needs one.
    let (script_filename, script_name, path_info, rewritten_query, origin) = match &site.docroot {
        None => (
            String::new(),
            String::new(),
            String::new(),
            None,
            phrust_routing::Origin::Docroot,
        ),
        Some(docroot) => match resolve(docroot, &uri, &site.index, &site.routing) {
            Resolution::NotFound => return Ok(not_found()),
            Resolution::Static { path } => {
                return Ok(match tokio::fs::read(&path).await {
                    Ok(bytes) => Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", phrust_routing::content_type(&path))
                        .body(Full::new(Bytes::from(bytes)))
                        .expect("response is well formed"),
                    Err(error) => {
                        tracing::warn!(%error, path = %path.display(), "static read failed");
                        not_found()
                    }
                });
            }
            Resolution::Script {
                path,
                script_name,
                path_info,
                query,
                origin,
            } => (
                path.display().to_string(),
                script_name,
                path_info,
                query,
                origin,
            ),
        },
    };
    // A fallback script is told which path it was asked for, and Apache's
    // rewrite replaces the query rather than appending to it.
    let query = rewritten_query
        .unwrap_or_else(|| request.uri().query().unwrap_or_default().to_owned());
    let headers = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();

    // Cap the buffered body so a client cannot stream unbounded data into the
    // master's memory. A declared Content-Length over the cap is refused before
    // reading; an undeclared body is truncated at the same ceiling.
    const MAX_BODY: u64 = 32 * 1024 * 1024;
    if let Some(len) = request
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        && len > MAX_BODY
    {
        return Ok(Response::builder()
            .status(StatusCode::PAYLOAD_TOO_LARGE)
            .body(Full::new(Bytes::from_static(b"413 Payload Too Large")))
            .expect("response is well formed"));
    }
    let body = match http_body_util::Limited::new(request.into_body(), MAX_BODY as usize)
        .collect()
        .await
    {
        Ok(collected) => collected.to_bytes().to_vec(),
        Err(_) => Vec::new(),
    };

    let php_request = PhpRequest {
        method,
        uri,
        query,
        headers,
        body,
        remote_addr,
        script_filename,
        script_name,
        path_info,
    };

    // Three-way, in this order.
    //
    // A generated asset goes to the fallback pool whatever its path, because
    // that decision is about which *script* runs, not which area owns the URL.
    // Otherwise the longest matching route prefix wins — longest, so a more
    // specific prefix can sit inside a broader one. Everything else is the
    // default worker.
    let chosen = match (origin, &fallback_pool) {
        (phrust_routing::Origin::Fallback, Some(fallback)) => fallback,
        _ => route_pools
            .iter()
            .filter(|(prefix, _)| route_matches(&path_for_routing, prefix))
            .max_by_key(|(prefix, _)| prefix.len())
            .map(|(_, routed)| routed)
            .unwrap_or(&pool),
    };

    match chosen.dispatch(php_request).await {
        Ok(php_response) => {
            let mut builder = Response::builder()
                .status(StatusCode::from_u16(php_response.status).unwrap_or(StatusCode::OK));
            for (name, value) in &php_response.headers {
                builder = builder.header(name, value);
            }
            // A header value hyper rejects must not panic the whole connection
            // task: fall back to a 502 the way a dispatch failure does.
            match builder.body(Full::new(Bytes::from(php_response.body))) {
                Ok(response) => Ok(response),
                Err(error) => {
                    tracing::error!(%error, "PHP produced a header the server cannot send");
                    Ok(Response::builder()
                        .status(StatusCode::BAD_GATEWAY)
                        .body(Full::new(Bytes::from_static(b"502 Bad Gateway")))
                        .expect("response is well formed"))
                }
            }
        }
        Err(error) => {
            tracing::error!(%error, "dispatch failed");
            Ok(Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(Full::new(Bytes::from_static(b"502 Bad Gateway")))
                .expect("response is well formed"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::route_matches;

    #[test]
    fn a_route_prefix_matches_on_segment_boundaries() {
        // Regression: raw starts_with sent /restaurant to the /rest pool — a
        // worker bound to the wrong area, answering 404 with no other symptom.
        assert!(route_matches("/rest", "/rest"));
        assert!(route_matches("/rest/V1/orders", "/rest"));
        assert!(!route_matches("/restaurant", "/rest"));
        assert!(!route_matches("/rest-old", "/rest"));
        assert!(!route_matches("/rest.php", "/rest"));
    }

    #[test]
    fn a_prefix_with_a_trailing_slash_owns_the_directory_not_the_name() {
        assert!(route_matches("/rest/V1/orders", "/rest/"));
        assert!(!route_matches("/rest", "/rest/"), "as in nginx: a location ending in '/' does not own the bare name");
        assert!(!route_matches("/restaurant", "/rest/"));
    }

    #[test]
    fn the_documented_graphql_example_without_a_trailing_slash_works() {
        assert!(route_matches("/graphql", "/graphql"));
        assert!(route_matches("/graphql/introspection", "/graphql"));
        assert!(!route_matches("/graphqlx", "/graphql"));
    }
}
