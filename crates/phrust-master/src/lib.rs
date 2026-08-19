//! HTTP/1 termination, document-root resolution, and dispatch to children.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod http;
mod pool;
mod resolve;
mod statics;

pub use http::{MasterError, Site, serve};
pub use pool::{PhpResponse, Pool, PoolError};
pub use resolve::{Resolution, Routing, resolve};
pub use statics::content_type;
