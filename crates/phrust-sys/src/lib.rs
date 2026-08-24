//! Raw FFI surface over the phrust C shim.
//!
//! Everything version-sensitive about PHP lives in `shim.c`, so this module
//! declares roughly ten stable functions rather than thousands of generated
//! bindings. Nothing here is safe to call concurrently: PHP's engine state is
//! process-global and phrust's children are single-threaded by design.
#![warn(missing_docs)]

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};

/// Errors raised by the PHP engine itself.
#[derive(Debug, thiserror::Error)]
pub enum SysError {
    /// `php_module_startup()` failed. PHP has already written the reason to the log.
    #[error("PHP engine failed to start")]
    Init,
    /// `php_request_startup()` failed.
    #[error("PHP request failed to start")]
    RequestStartup,
    /// The script failed to compile or execute.
    #[error("PHP script execution failed")]
    Execute,
    /// A PHP fatal error unwound the engine.
    #[error("PHP fatal error")]
    Fatal,
    /// A path or ini string contained an interior NUL byte.
    #[error("string contained an interior NUL byte")]
    Nul(#[from] std::ffi::NulError),
}

unsafe extern "C" {
    fn phrust_php_init(ini_overrides: *const c_char) -> c_int;
    fn phrust_php_shutdown();
    fn phrust_php_version() -> *const c_char;
    fn phrust_request_startup() -> c_int;
    fn phrust_execute_file(filename: *const c_char) -> c_int;
    fn phrust_request_shutdown();
    fn phrust_sapi_activate();
    fn phrust_activate_request() -> c_int;
    fn phrust_sapi_deactivate();
    fn phrust_refresh_superglobals();
    fn phrust_finish_request_output();
    fn phrust_set_request_info(
        method: *const c_char,
        request_uri: *const c_char,
        query_string: *const c_char,
        content_type: *const c_char,
        content_length: usize,
        cookies: *const c_char,
    );
    fn phrust_activate_user_ini(docroot: *const c_char, script_path: *const c_char);
    fn phrust_register_variable(
        name: *const c_char,
        value: *const c_char,
        track_vars_array: *mut c_void,
    );
}

thread_local! {
    /// Output written by PHP since the last [`take_output`].
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// State for the request currently being served.
    static REQUEST: RefCell<RequestState> = RefCell::new(RequestState::default());
}

/// Everything the SAPI callbacks need to serve one request.
///
/// A child is single-threaded and serves one request at a time, so a
/// thread-local is the whole synchronisation story.
#[derive(Debug, Default)]
struct RequestState {
    /// Entries to add to `$_SERVER`, beyond what PHP derives itself.
    server_vars: Vec<(CString, CString)>,
    /// Request body, consumed by PHP through `read_post`.
    body: Vec<u8>,
    /// How much of `body` PHP has already read.
    body_read: usize,
    /// Status code PHP set, defaulting to 200.
    status: u16,
    /// Response headers PHP set.
    headers: Vec<(String, String)>,
}

/// Invoked by PHP's SAPI whenever a script produces output.
///
/// # Safety
/// Called only by the C shim, with a valid pointer and matching length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_ub_write(buf: *const c_char, len: usize) -> usize {
    if buf.is_null() || len == 0 {
        return 0;
    }
    // SAFETY: PHP guarantees `buf` points to `len` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(buf.cast::<u8>(), len) };
    OUTPUT.with(|out| out.borrow_mut().extend_from_slice(bytes));
    len
}

/// Invoked by PHP for engine-level log messages.
///
/// # Safety
/// Called only by the C shim, with a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_log_message(message: *const c_char, _syslog_type: c_int) {
    if message.is_null() {
        return;
    }
    // SAFETY: PHP always passes a NUL-terminated string.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    eprintln!("php: {text}");
}

/// Removes and returns everything PHP has written since the last call.
pub fn take_output() -> Vec<u8> {
    OUTPUT.with(|out| std::mem::take(&mut *out.borrow_mut()))
}

/// Starts the PHP engine.
///
/// Must be called exactly once per process, before any `fork()`.
/// `ini_overrides` is a newline-separated list of ini directives.
pub fn init(ini_overrides: &str) -> Result<(), SysError> {
    let ini = CString::new(ini_overrides)?;
    // SAFETY: `ini` outlives the call; the shim copies what it needs.
    let rc = unsafe { phrust_php_init(ini.as_ptr()) };
    if rc == 0 { Ok(()) } else { Err(SysError::Init) }
}

/// Stops the PHP engine.
pub fn shutdown() {
    // SAFETY: safe to call after a successful `init`.
    unsafe { phrust_php_shutdown() }
}

/// The PHP version this binary is linked against.
pub fn php_version() -> String {
    // SAFETY: the shim returns a static NUL-terminated string.
    unsafe { CStr::from_ptr(phrust_php_version()) }
        .to_string_lossy()
        .into_owned()
}

/// Begins a PHP request.
pub fn request_startup() -> Result<(), SysError> {
    // SAFETY: valid after a successful `init`.
    if unsafe { phrust_request_startup() } == 0 {
        Ok(())
    } else {
        Err(SysError::RequestStartup)
    }
}

/// How a script finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    /// It ran to the end of the file.
    Ran,
    /// It called `exit()` or `die()`.
    ///
    /// Normal termination, not an error: Symfony's Runtime does this at the end
    /// of every request, and so does a great deal of ordinary PHP.
    Exited,
}

/// Compiles and executes a file inside the current request.
pub fn execute_file(path: &str) -> Result<Completion, SysError> {
    let c_path = CString::new(path)?;
    // SAFETY: `c_path` outlives the call; PHP copies the filename.
    match unsafe { phrust_execute_file(c_path.as_ptr()) } {
        0 => Ok(Completion::Ran),
        -3 => Ok(Completion::Exited),
        -2 => Err(SysError::Fatal),
        _ => Err(SysError::Execute),
    }
}

/// Ends the current PHP request.
pub fn request_shutdown() {
    // SAFETY: valid after `request_startup`.
    unsafe { phrust_request_shutdown() }
}

/// Resets SAPI-side request state without touching the executor heap.
pub fn sapi_activate() {
    // SAFETY: valid inside an open request.
    unsafe { phrust_sapi_activate() }
}

/// Tears down SAPI-side request state.
pub fn sapi_deactivate() {
    // SAFETY: valid after `sapi_activate`.
    unsafe { phrust_sapi_deactivate() }
}

/// Rebuilds the superglobals from the current request info.
pub fn refresh_superglobals() {
    // SAFETY: valid inside an open request.
    unsafe { phrust_refresh_superglobals() }
}

/// Invoked by PHP while it builds `$_SERVER`.
///
/// # Safety
/// Called only by the C shim, with the zval it was handed by the engine.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_register_variables(track_vars_array: *mut c_void) {
    // The borrow is released before each call into PHP, and deliberately.
    // `php_register_variable` allocates, so a request that exhausts
    // memory_limit here reaches zend_error_noreturn() and longjmps — past
    // every Rust frame between the engine and this one, running no
    // destructors. A `Ref` held across that call would never be released, and
    // the next `borrow_mut` would panic inside an `extern "C"` function, which
    // is an abort rather than an error.
    let count = REQUEST.with(|state| state.borrow().server_vars.len());
    for index in 0..count {
        let pointers = REQUEST.with(|state| {
            let state = state.borrow();
            let (name, value) = &state.server_vars[index];
            (name.as_ptr(), value.as_ptr())
        });
        // SAFETY: the pointers are valid C strings owned by `REQUEST`, which
        // is not mutated while PHP is building superglobals, and
        // `track_vars_array` is the engine's own zval.
        unsafe { phrust_register_variable(pointers.0, pointers.1, track_vars_array) };
    }
}

/// Invoked by PHP for each response header, as `Name: value`.
///
/// # Safety
/// Called only by the C shim, with a valid pointer and matching length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_header(line: *const c_char, len: usize) {
    if line.is_null() || len == 0 {
        return;
    }
    // SAFETY: PHP guarantees `line` points to `len` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(line.cast::<u8>(), len) };
    let text = String::from_utf8_lossy(bytes);
    // PHP hands us the raw header line; anything without a colon is malformed
    // and dropping it is better than emitting an invalid response.
    if let Some((name, value)) = text.split_once(':') {
        REQUEST.with(|state| {
            state
                .borrow_mut()
                .headers
                .push((name.trim().to_owned(), value.trim().to_owned()))
        });
    }
}

/// Invoked by PHP with the response status code.
///
/// # Safety
/// Called only by the C shim.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_status(status: c_int) {
    // PHP uses 0 to mean "not set", which is 200 on the wire.
    let status = if (100..=599).contains(&status) {
        status as u16
    } else {
        200
    };
    REQUEST.with(|state| state.borrow_mut().status = status);
}

/// Invoked by PHP to read the request body.
///
/// # Safety
/// Called only by the C shim, with a buffer of at least `count` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_read_post(buffer: *mut c_char, count: usize) -> usize {
    if buffer.is_null() || count == 0 {
        return 0;
    }
    REQUEST.with(|state| {
        let mut state = state.borrow_mut();
        let remaining = state.body.len().saturating_sub(state.body_read);
        let n = remaining.min(count);
        if n > 0 {
            let from = state.body_read;
            // SAFETY: `buffer` has room for `count` >= `n` bytes, and the
            // source slice is in range by construction.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    state.body[from..from + n].as_ptr(),
                    buffer.cast::<u8>(),
                    n,
                )
            };
            state.body_read += n;
        }
        n
    })
}

/// Everything needed to serve one request.
#[derive(Debug, Clone)]
pub struct RequestInfo {
    /// HTTP method, uppercase.
    pub method: String,
    /// Path component of the request target.
    pub uri: String,
    /// Raw query string, without the leading `?`.
    pub query: String,
    /// `Content-Type` header, if any.
    pub content_type: Option<String>,
    /// Raw `Cookie` header, if any.
    pub cookies: Option<String>,
    /// Entries to add to `$_SERVER`.
    pub server_vars: Vec<(String, String)>,
    /// Request body.
    pub body: Vec<u8>,
}

/// What PHP produced for a request.
#[derive(Debug)]
pub struct ResponseParts {
    /// Status code.
    pub status: u16,
    /// Response headers.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
}

fn to_c(value: &str) -> CString {
    // A NUL in a header or URI is a protocol violation; truncating at it is
    // the same thing every other server does.
    CString::new(value).unwrap_or_else(|error| {
        let bytes = error.into_vec();
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        CString::new(&bytes[..end]).expect("truncated at the first NUL")
    })
}

/// Prepares the engine to serve `info`, reusing the already-booted heap.
///
/// This cycles SAPI-side state only. It never calls `php_request_shutdown`,
/// which would free the request arena and destroy the booted application —
/// see `docs/internals/warm-request-mechanism.md`.
pub fn begin_request(info: &RequestInfo) -> Result<(), SysError> {
    // Discard the previous request's SAPI state before installing the new one.
    // SAFETY: valid inside an open request.
    unsafe { phrust_sapi_deactivate() };

    install_request(info);
    let _ = take_output();

    // SAFETY: request info must be in place before `sapi_activate` sets up POST
    // reading, and superglobals are rebuilt from both. Guarded on the C side:
    // building superglobals allocates, and a bailout here would otherwise
    // longjmp through these Rust frames without unwinding them.
    if unsafe { phrust_activate_request() } == 0 {
        return Err(SysError::Fatal);
    }

    activate_user_ini(info);
    Ok(())
}

/// How a request ends, which decides whether PHP's shutdown sequence runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestEnd {
    /// The child will serve more requests, so the warm heap must survive.
    ///
    /// PHP's request shutdown is **not** run: it would free the request arena
    /// and destroy the booted application. Sessions therefore are not written
    /// back automatically and the application must call `session_write_close()`
    /// itself. See `docs/internals/warm-request-mechanism.md`.
    Reuse,
    /// This was the child's last request, so PHP's full shutdown can run.
    ///
    /// Sessions are written back, destructors run, and functions registered
    /// with `register_shutdown_function()` fire. The child exits immediately
    /// afterwards, so there is nothing left to protect.
    Final,
}

/// Runs one complete PHP request cycle, the way php-fpm does.
///
/// `php_request_startup` builds the superglobals from the request info set
/// here, and `php_request_shutdown` destroys every trace of the request
/// afterwards — userland globals, classes declared at run time, sessions
/// written back, destructors run.
///
/// This is what lets a long-lived child serve many requests from an
/// application that assumes one request per process. Nothing survives, so
/// nothing leaks; the cost is that a warm heap cannot survive either, which is
/// why this and the fork-per-request model are alternatives rather than layers.
pub fn serve_isolated(info: &RequestInfo, script: &str) -> Result<ResponseParts, SysError> {
    install_request(info);

    // SAFETY: valid after `init`; paired with the shutdown below.
    if unsafe { phrust_request_startup() } != 0 {
        return Err(SysError::RequestStartup);
    }
    activate_user_ini(info);
    let _ = take_output();

    let executed = execute_file(script);

    // SAFETY: paired with the startup above. Runs shutdown functions, writes
    // sessions back and frees the request arena.
    unsafe { phrust_request_shutdown() };

    let body = take_output();
    let mut parts = REQUEST.with(|state| {
        let state = state.borrow();
        ResponseParts {
            status: state.status,
            headers: state.headers.clone(),
            body,
        }
    });
    match executed {
        // A PHP fatal is the *application's* failure, not phrust's: PHP has
        // already written its error output into the body and set the status to
        // 500, so this is a complete response and the client should get it.
        // Discarding it here sent an empty 500 and hid the error from whoever
        // had to debug it. Only a phrust-level failure has nothing to send.
        Ok(_) => Ok(parts),
        Err(SysError::Fatal) | Err(SysError::Execute) => {
            // PHP promotes a fatal to 500 only when display_errors is *off*
            // (main.c guards it with `!PG(display_errors)`), because otherwise
            // the error text is the page. phrust runs with display_errors on so
            // the message reaches the client, which means phrust owns the
            // status. Without this a fatal is served as a 200.
            if parts.status < 400 {
                parts.status = 500;
            }
            Ok(parts)
        }
        Err(other) => Err(other),
    }
}

/// Applies `.user.ini`, as php-fpm does, for the script this request will run.
///
/// Called from both execution paths. There are two, and they do not share a
/// request-startup call: worker mode cycles the SAPI through `begin_request`,
/// and request-cycle mode runs a full PHP request through `serve_isolated`.
/// Wiring this into only one of them applied a store's own limits under one
/// isolation model and silently ignored them under the other.
fn activate_user_ini(info: &RequestInfo) {
    let var = |name: &str| {
        info.server_vars
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let (Some(docroot), Some(script)) = (var("DOCUMENT_ROOT"), var("SCRIPT_FILENAME")) else {
        return;
    };
    let docroot = to_c(docroot);
    let script = to_c(script);
    // SAFETY: both strings are NUL-terminated and outlive the call, which
    // copies whatever it keeps.
    unsafe { phrust_activate_user_ini(docroot.as_ptr(), script.as_ptr()) };
}

/// Points PHP at this request without starting or cycling anything.
fn install_request(info: &RequestInfo) {
    REQUEST.with(|state| {
        let mut state = state.borrow_mut();
        state.server_vars = info
            .server_vars
            .iter()
            .map(|(name, value)| (to_c(name), to_c(value)))
            .collect();
        state.body = info.body.clone();
        state.body_read = 0;
        state.status = 200;
        state.headers.clear();
    });

    let method = to_c(&info.method);
    let uri = to_c(&info.uri);
    let query = to_c(&info.query);
    let content_type = info.content_type.as_deref().map(to_c);
    let cookies = info.cookies.as_deref().map(to_c);

    // SAFETY: the shim copies every string, so these may be dropped after.
    unsafe {
        phrust_set_request_info(
            method.as_ptr(),
            uri.as_ptr(),
            query.as_ptr(),
            content_type.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            info.body.len(),
            cookies.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
        );
    }
}

/// Flushes output and collects the status, headers and body PHP produced.
pub fn finish_request(end: RequestEnd) -> ResponseParts {
    match end {
        // SAFETY: both are valid inside an open request.
        RequestEnd::Reuse => unsafe { phrust_finish_request_output() },
        RequestEnd::Final => unsafe { phrust_request_shutdown() },
    }
    let body = take_output();
    REQUEST.with(|state| {
        let state = state.borrow();
        ResponseParts {
            status: state.status,
            headers: state.headers.clone(),
            body,
        }
    })
}

// ── the worker contract ─────────────────────────────────────────────────────

thread_local! {
    /// Wired up for the lifetime of a worker script; `None` otherwise.
    static WORKER: RefCell<Option<WorkerBridge>> = const { RefCell::new(None) };
}

/// Connects `phrust_handle_request()` to whatever is delivering requests.
///
/// The PHP script owns the loop, so the server has to be callable *from* PHP
/// rather than the other way round. These two closures are that interface.
struct WorkerBridge {
    /// Blocks until the next request arrives, or `None` when the child retires.
    next: Box<dyn FnMut() -> Option<RequestInfo>>,
    /// Sends the response the handler produced.
    finish: Box<dyn FnMut(ResponseParts)>,
}

/// Invoked by `phrust_handle_request()` before calling the handler.
///
/// # Safety
/// Called only by the C shim, from inside a worker script.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_worker_next_request() -> c_int {
    // Three outcomes, not two. "No bridge installed" means the script called
    // phrust_handle_request() outside worker mode, which is a configuration
    // error and must be said out loud; "bridge, but no more work" means the
    // child is retiring, which is the loop ending normally. Collapsing them
    // into one `false` made the first look like the second: the loop body
    // never ran, the script fell off its end, and the client got a blank 200.
    let installed = WORKER.with(|worker| worker.borrow().is_some());
    if !installed {
        return -1;
    }

    let info = WORKER.with(|worker| {
        worker
            .borrow_mut()
            .as_mut()
            .and_then(|bridge| (bridge.next)())
    });

    match info {
        Some(info) => {
            // Cycle the SAPI, not the request: the application stays booted,
            // which is the whole point of a worker.
            if begin_request(&info).is_err() {
                return 0;
            }
            1
        }
        None => 0,
    }
}

/// Invoked by `phrust_handle_request()` after the handler returns.
///
/// # Safety
/// Called only by the C shim, from inside a worker script.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_worker_finish() {
    let parts = finish_request(RequestEnd::Reuse);
    WORKER.with(|worker| {
        if let Some(bridge) = worker.borrow_mut().as_mut() {
            (bridge.finish)(parts);
        }
    });
}

/// Runs a worker script, which boots the application once and then loops.
///
/// The script is executed inside a single PHP request that is never shut down,
/// so everything it builds survives for the child's lifetime. Each iteration of
/// its loop cycles only the SAPI — superglobals, headers, the POST buffer — via
/// `phrust_handle_request()`.
///
/// Returns when the script's loop ends, which happens when `next` yields
/// `None`.
pub fn run_worker(
    script: &str,
    next: impl FnMut() -> Option<RequestInfo> + 'static,
    finish: impl FnMut(ResponseParts) + 'static,
) -> Result<(), SysError> {
    WORKER.with(|worker| {
        *worker.borrow_mut() = Some(WorkerBridge {
            next: Box::new(next),
            finish: Box::new(finish),
        });
    });

    // One request context for the whole worker, exactly as the zygote does for
    // a warm heap: the script's globals must outlive any individual request.
    let started = unsafe { phrust_request_startup() } == 0;
    let result = if started {
        // `PHRUST_WORKER` has to be visible to the script's *boot*, not only to
        // its requests. A resident application checks it before entering the
        // loop and refuses to run otherwise, so a marker that appears only once
        // a request arrives is invisible exactly where it is needed: the guard
        // sees nothing, the script returns before its loop, the child exits,
        // and the zygote respawns it forever while every request hangs with
        // nothing logged.
        install_request(&RequestInfo {
            method: "GET".to_owned(),
            uri: String::new(),
            query: String::new(),
            content_type: None,
            cookies: None,
            server_vars: vec![("PHRUST_WORKER".to_owned(), "1".to_owned())],
            body: Vec::new(),
        });
        refresh_superglobals();
        let _ = take_output();
        execute_file(script).map(|_| ())
    } else {
        Err(SysError::RequestStartup)
    };

    WORKER.with(|worker| *worker.borrow_mut() = None);
    result
}
