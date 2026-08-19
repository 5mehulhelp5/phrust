//! HTTP/1 termination.

use std::convert::Infallible;
use std::net::SocketAddr;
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

/// Failures that stop the server.
#[derive(Debug, thiserror::Error)]
pub enum MasterError {
    /// The listening socket could not be bound or accepted on.
    #[error("listener: {0}")]
    Io(#[from] std::io::Error),
}

/// Serves HTTP/1 until the process is stopped.
pub async fn serve(listen: SocketAddr, pool: Arc<Pool>) -> Result<(), MasterError> {
    let listener = TcpListener::bind(listen).await?;
    tracing::info!(%listen, "phrust listening");

    loop {
        let (stream, peer) = listener.accept().await?;
        let pool = Arc::clone(&pool);
        let remote_addr = peer.ip().to_string();
        tokio::spawn(async move {
            let service = service_fn(move |request| {
                handle(request, Arc::clone(&pool), remote_addr.clone())
            });
            if let Err(error) = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                tracing::debug!(%error, "connection closed");
            }
        });
    }
}

async fn handle(
    request: Request<Incoming>,
    pool: Arc<Pool>,
    remote_addr: String,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let method = request.method().as_str().to_owned();
    let uri = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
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

    let body = match request.into_body().collect().await {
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
    };

    match pool.dispatch(php_request).await {
        Ok(php_response) => {
            let mut builder = Response::builder()
                .status(StatusCode::from_u16(php_response.status).unwrap_or(StatusCode::OK));
            for (name, value) in &php_response.headers {
                builder = builder.header(name, value);
            }
            Ok(builder
                .body(Full::new(Bytes::from(php_response.body)))
                .expect("response is well formed"))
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
