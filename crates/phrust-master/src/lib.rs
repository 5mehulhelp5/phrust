//! HTTP/1 termination and dispatch to children.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod http;
mod pool;
mod status;

pub use http::{MasterError, Site, serve};
pub use pool::{LocalReply, LocalWorker, LocalWorkers, PhpResponse, Pool, PoolError};
pub use status::{Status, serve as serve_status, serve_listener as serve_status_listener};
// Resolution lives in phrust-routing because a child serving its own socket
// applies exactly the same rules; re-exported so callers keep one import path.
pub use phrust_routing::{Fallback, Resolution, Routing, content_type, resolve};
