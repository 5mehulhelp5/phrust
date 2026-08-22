//! Turning a request path into something to serve.
//!
//! This lives in its own crate because two very different things need it: the
//! master, which resolves on behalf of a pool of children, and a child serving
//! its own socket directly. Both must apply exactly the same rules — the
//! security boundary cannot depend on which of them answered.

#![warn(missing_docs)]

mod resolve;
mod statics;

pub use resolve::{Fallback, Origin, Resolution, Routing, resolve};
pub use statics::content_type;
