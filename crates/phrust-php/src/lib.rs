//! Safe wrappers over the embedded PHP engine.
//!
//! `phrust-sys` is the raw FFI surface; this crate is what the rest of phrust
//! uses. Each PHP request stays on its owning thread.
#![warn(missing_docs)]

mod interpreter;
mod serve;

pub use interpreter::{Interpreter, PhpError, Request, execute_in_current_request};
pub use phrust_sys::{
    NativeInput, RequestEnd, RequestFormat, RequestInfo, ResponseParts, WorkerRequest,
    WorkerThread, after_fork, arm_worker_deadline, is_zts, poll_worker_deadlines, run_http_worker,
    run_worker, run_worker_thread, set_native_requests, set_worker_recycle_limit, shutdown,
};
pub use serve::{HttpRequest, Served, request_info, serve, serve_isolated};
