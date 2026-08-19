//! Safe wrappers over the embedded PHP engine.
//!
//! `phrust-sys` is the raw FFI surface; this crate is what the rest of phrust
//! uses. It upholds PHP's single-threaded, process-global contract so that
//! callers never have to think about it.
#![warn(missing_docs)]

mod interpreter;

pub use interpreter::{Interpreter, PhpError, Request, execute_in_current_request};
