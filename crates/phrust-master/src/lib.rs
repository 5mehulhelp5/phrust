//! HTTP/1 termination and dispatch to zygote children.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod http;
mod pool;

pub use http::{MasterError, serve};
pub use pool::{PhpResponse, Pool, PoolError};
