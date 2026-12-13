//! HTTP/1 termination.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use phrust_proto::PhpRequest;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::time::timeout;

use crate::pool::{Pool, PoolError};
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

/// Wall clock a client gets to deliver its request line and headers.
///
/// Applied independently of the connection and body budgets.
const HEAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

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

    let mut connections = tokio::task::JoinSet::new();
    let (shutdown, _) = watch::channel(());
    let budget = Arc::new(Semaphore::new(128 * 1024 * 1024));
    loop {
        let (stream, peer) = tokio::select! {
            _ = connections.join_next(), if !connections.is_empty() => continue,
            accepted = listener.accept(), if connections.len() < 1024 => accepted?,
            _ = terminate.recv() => break,
            _ = interrupt.recv() => break,
        };
        let pool = Arc::clone(&pool);
        let fallback_pool = fallback_pool.clone();
        let route_pools = route_pools.clone();
        let site = site.clone();
        let remote_addr = peer.ip().to_string();
        let mut stop = shutdown.subscribe();
        let budget = budget.clone();
        connections.spawn(async move {
            let service = service_fn(move |request| {
                handle(
                    request,
                    Arc::clone(&pool),
                    fallback_pool.clone(),
                    route_pools.clone(),
                    site.clone(),
                    remote_addr.clone(),
                    budget.clone(),
                )
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEAD_TIMEOUT)
                .serve_connection(TokioIo::new(stream), service);
            tokio::pin!(connection);
            let result = tokio::select! {
                result = &mut connection => result,
                _ = stop.changed() => {
                    connection.as_mut().graceful_shutdown();
                    connection.await
                }
            };
            if let Err(error) = result {
                tracing::debug!(%error, "connection closed");
            }
        });
    }

    drop(listener);
    for pool in &all_pools {
        pool.begin_drain();
    }
    shutdown.send_replace(());
    let drain = async {
        while connections.join_next().await.is_some() {}
        // Client disconnects can leave independent dispatch tasks running.
        while all_pools.iter().any(|pool| pool.busy() != 0) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    if timeout(shutdown_grace, drain).await.is_err() {
        for pool in &all_pools {
            pool.cancel_queued();
        }
        tracing::warn!(
            connections = connections.len(),
            busy = all_pools.iter().map(|p| p.busy()).sum::<usize>(),
            grace_seconds = shutdown_grace.as_secs(),
            "grace period expired with requests still running"
        );
    } else {
        tracing::info!("drained");
    }
    Ok(())
}

/// Whether a header from PHP describes the framing of the response.
///
/// Framing is the server's to decide, and an application that sets its own is
/// describing a different response than the one being sent. A `Content-Length`
/// from PHP is the dangerous case: hyper writes the number the application
/// gave while framing the body that actually exists, so a keep-alive client or
/// a proxy reads the remainder as the start of the next response — response
/// splitting, against whoever's request is next on that connection.
///
/// A child serving its own socket already drops these, for the same reason and
/// with the same list; see `write_response` in phrust-zygote. The master and a
/// child must not disagree about something this load-bearing.
fn is_framing_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("content-length")
        || name.eq_ignore_ascii_case("connection")
        || name.eq_ignore_ascii_case("transfer-encoding")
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

/// The response body type: either bytes already in hand, or a file being read.
type ResponseBody = BoxBody<Bytes, std::io::Error>;

/// Wraps bytes that are already in memory.
fn fixed(bytes: Bytes) -> ResponseBody {
    Full::new(bytes).map_err(|never| match never {}).boxed()
}

/// How much of a file is read at a time.
const FILE_CHUNK: usize = 64 * 1024;

/// Streams a file to the client instead of buffering it.
///
/// `tokio::fs::read` put the whole file in the master's memory before sending a
/// byte, with no ceiling and nothing above it capping concurrency — so one
/// large asset multiplied by however many clients asked for it at once was the
/// master's resident size, and `HEAD` was the cheapest way to ask, because
/// hyper discards the body only after it has been produced. Reading a chunk at
/// a time bounds that to the chunk size per in-flight response, whatever the
/// file.
struct FileBody {
    file: tokio::fs::File,
    remaining: u64,
}

impl hyper::body::Body for FileBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        use std::task::Poll;
        use tokio::io::AsyncRead;
        if self.remaining == 0 {
            return Poll::Ready(None);
        }
        let want = FILE_CHUNK.min(self.remaining as usize);
        let mut buffer = vec![0u8; want];
        let mut read = tokio::io::ReadBuf::new(&mut buffer);
        match std::pin::Pin::new(&mut self.file).poll_read(context, &mut read) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(error)) => Poll::Ready(Some(Err(error))),
            Poll::Ready(Ok(())) => {
                let filled = read.filled().len();
                if filled == 0 {
                    // Shorter than its own metadata said. The response is
                    // already framed by that length, so ending here is the
                    // honest failure: the client sees a truncated body rather
                    // than a wrong one.
                    self.remaining = 0;
                    return Poll::Ready(None);
                }
                buffer.truncate(filled);
                self.remaining -= filled as u64;
                Poll::Ready(Some(Ok(hyper::body::Frame::data(Bytes::from(buffer)))))
            }
        }
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::with_exact(self.remaining)
    }
}

/// Opens a static file and reports how many bytes it will send.
///
/// The length comes from the open file's own metadata rather than a separate
/// `stat`, so the size framing the response belongs to the file being read and
/// not to whatever was at that path a moment earlier.
async fn open_static(path: &std::path::Path) -> std::io::Result<(tokio::fs::File, u64)> {
    let file = tokio::fs::File::open(path).await?;
    let length = file.metadata().await?.len();
    Ok((file, length))
}

fn not_found() -> Response<ResponseBody> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header("content-type", "text/plain; charset=utf-8")
        .body(fixed(Bytes::from_static(b"404 Not Found")))
        .expect("response is well formed")
}

async fn handle(
    request: Request<Incoming>,
    pool: Arc<Pool>,
    fallback_pool: Option<Arc<Pool>>,
    route_pools: Vec<(String, Arc<Pool>)>,
    site: Site,
    remote_addr: String,
    budget: Arc<Semaphore>,
) -> Result<Response<ResponseBody>, Infallible> {
    let method = request.method().as_str().to_owned();
    let uri = request.uri().path().to_owned();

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
                return Ok(match open_static(&path).await {
                    Ok((file, length)) => Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", phrust_routing::content_type(&path))
                        .body(
                            FileBody {
                                file,
                                remaining: length,
                            }
                            .boxed(),
                        )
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
    let query =
        rewritten_query.unwrap_or_else(|| request.uri().query().unwrap_or_default().to_owned());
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
    // reading; an undeclared body that reaches the same ceiling is refused when
    // it gets there, rather than truncated and served as though it were whole.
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
            .body(fixed(Bytes::from_static(b"413 Payload Too Large")))
            .expect("response is well formed"));
    }
    // Reserve before collecting, including time queued for a worker.
    // Unknown (chunked) bodies must fit in full without a second reservation.
    let reserve = request
        .body()
        .size_hint()
        .upper()
        .unwrap_or(MAX_BODY)
        .min(MAX_BODY);
    let Ok(_reservation) = budget.try_acquire_many_owned(reserve as u32) else {
        return Ok(error_response(StatusCode::SERVICE_UNAVAILABLE));
    };
    let collect = http_body_util::Limited::new(request.into_body(), MAX_BODY as usize).collect();
    let body = match timeout(Duration::from_secs(30), collect).await {
        Ok(Ok(collected)) => collected.to_bytes().to_vec(),
        Ok(Err(_)) => return Ok(error_response(StatusCode::PAYLOAD_TOO_LARGE)),
        Err(_) => return Ok(error_response(StatusCode::REQUEST_TIMEOUT)),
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
            .filter(|(prefix, _)| route_matches(&php_request.uri, prefix))
            .max_by_key(|(prefix, _)| prefix.len())
            .map(|(_, routed)| routed)
            .unwrap_or(&pool),
    };

    match chosen.dispatch(php_request).await {
        Ok(php_response) => {
            let mut builder = Response::builder()
                .status(StatusCode::from_u16(php_response.status).unwrap_or(StatusCode::OK));
            for (name, value) in &php_response.headers {
                if is_framing_header(name) {
                    continue;
                }
                builder = builder.header(name, value);
            }
            // A header value hyper rejects must not panic the whole connection
            // task: fall back to a 502 the way a dispatch failure does.
            match builder.body(fixed(php_response.into_body())) {
                Ok(response) => Ok(response),
                Err(error) => {
                    tracing::error!(%error, "PHP produced a header the server cannot send");
                    Ok(Response::builder()
                        .status(StatusCode::BAD_GATEWAY)
                        .body(fixed(Bytes::from_static(b"502 Bad Gateway")))
                        .expect("response is well formed"))
                }
            }
        }
        Err(error) => {
            tracing::error!(%error, "dispatch failed");
            Ok(error_response(match error {
                PoolError::Busy => StatusCode::SERVICE_UNAVAILABLE,
                PoolError::Timeout => StatusCode::GATEWAY_TIMEOUT,
                _ => StatusCode::BAD_GATEWAY,
            }))
        }
    }
}

fn error_response(status: StatusCode) -> Response<ResponseBody> {
    Response::builder()
        .status(status)
        .body(fixed(Bytes::from(status.to_string())))
        .expect("static HTTP error response")
}

#[cfg(test)]
mod tests {
    use super::{is_framing_header, route_matches};

    #[test]
    fn php_does_not_get_to_frame_the_response() {
        // A Content-Length from the application described a body that is not
        // the one being sent, and hyper wrote it verbatim: the peer then read
        // the rest of the real body as the next response. The child has always
        // dropped these; the master forwarded them.
        for name in [
            "content-length",
            "Content-Length",
            "CONTENT-LENGTH",
            "connection",
            "Connection",
            "transfer-encoding",
            "Transfer-Encoding",
        ] {
            assert!(is_framing_header(name), "{name} must not come from PHP");
        }
    }

    #[test]
    fn every_other_header_still_reaches_the_client() {
        // The application owns its own headers; only framing is the server's.
        for name in [
            "content-type",
            "set-cookie",
            "location",
            "cache-control",
            "x-content-length-note",
            "content-encoding",
        ] {
            assert!(!is_framing_header(name), "{name} must reach the client");
        }
    }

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
        assert!(
            !route_matches("/rest", "/rest/"),
            "as in nginx: a location ending in '/' does not own the bare name"
        );
        assert!(!route_matches("/restaurant", "/rest/"));
    }

    #[test]
    fn the_documented_graphql_example_without_a_trailing_slash_works() {
        assert!(route_matches("/graphql", "/graphql"));
        assert!(route_matches("/graphql/introspection", "/graphql"));
        assert!(!route_matches("/graphqlx", "/graphql"));
    }
}
