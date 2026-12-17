//! Raw FFI surface over the phrust C shim.
//!
//! Everything version-sensitive about PHP lives in `shim.c`, so this module
//! declares roughly ten stable functions rather than thousands of generated
//! bindings. The engine is owned by its initializing thread. Only the ZTS
//! worker entry point can attach additional threads.
#![warn(missing_docs)]

mod request;
mod store;

pub use request::{NativeInput, RequestFormat, WorkerRequest};

use request::{RequestBuffers, ServerVar};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_int};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};
use std::thread::{self, ThreadId};

/// Errors raised by the PHP engine itself.
#[derive(Debug, Clone, thiserror::Error)]
pub enum SysError {
    /// `php_module_startup()` failed. PHP has already written the reason to the log.
    #[error("PHP engine failed to start")]
    Init,
    /// Concurrent PHP interpreters require a thread-safe library.
    #[error("in-process workers require PHP built with --enable-zts")]
    RequiresZts,
    /// Only the thread which initialized the NTS engine may enter it.
    #[error("PHP is owned by a different thread")]
    WrongThread,
    /// A request is already active or the engine is in the wrong phase.
    #[error("invalid PHP request lifecycle transition")]
    Lifecycle,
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
    fn phrust_php_init(
        ini_overrides: *const c_char,
        ini_file: *const c_char,
        native_requests: bool,
    ) -> c_int;
    fn phrust_php_prepare_fork() -> c_int;
    fn phrust_php_after_fork() -> c_int;
    fn phrust_php_shutdown();
    fn phrust_php_zts() -> c_int;
    fn phrust_php_heap() -> usize;
    fn phrust_thread_start();
    fn phrust_arm_deadline(seconds: u32);
    fn phrust_poll_deadlines() -> usize;
    fn phrust_thread_reset();
    fn phrust_thread_stop();
    fn phrust_php_version() -> *const c_char;
    fn phrust_request_startup() -> c_int;
    fn phrust_execute_file(filename: *const c_char) -> c_int;
    fn phrust_request_shutdown() -> c_int;
    fn phrust_activate_request() -> c_int;
    fn phrust_sapi_deactivate() -> c_int;
    fn phrust_finish_request_output() -> c_int;
    fn phrust_set_request_info(
        method: *mut c_char,
        request_uri: *mut c_char,
        query_string: *mut c_char,
        content_type: *mut c_char,
        content_length: usize,
        cookies: *mut c_char,
        root: *const c_char,
        script: *const c_char,
        strings: *const c_char,
        vars: *const ServerVar,
        count: usize,
        remote_addr: *const c_char,
        body: *const u8,
        script_name: *const c_char,
        path_info: *const c_char,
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
    buffers: RequestBuffers,
    /// Request body, consumed by PHP through `read_post`.
    body: Vec<u8>,
    /// How much of `body` PHP has already read.
    body_read: usize,
    overflow: bool,
    header_bytes: usize,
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
    OUTPUT.with(|out| {
        let mut out = out.borrow_mut();
        if out.len().saturating_add(len) > 32 * 1024 * 1024 {
            REQUEST.with(|state| state.borrow_mut().overflow = true);
        } else {
            out.extend_from_slice(bytes);
        }
    });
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

// A single owner enters the non-thread-safe engine. The zygote forks
// on that same thread, inheriting both the owner and the open request.
static OWNER: OnceLock<Result<ThreadId, SysError>> = OnceLock::new();
// A read guard spans each attached thread's entire PHP lifetime. Shutdown
// must have exclusive access and can only run on the original thread.
static ZTS_RUNNING: RwLock<bool> = RwLock::new(false);

#[derive(Copy, Clone, PartialEq, Eq)]
enum Phase {
    Cold,
    Idle,
    Active,
    Stopped,
}
thread_local! {
    static PHASE: Cell<Phase> = const { Cell::new(Phase::Cold) };
}

fn require(phase: Phase) -> Result<(), SysError> {
    if PHASE.get() == phase {
        Ok(())
    } else {
        Err(SysError::Lifecycle)
    }
}

/// Initialize PHP once. Later calls on the owning thread reuse its settings.
pub fn init(ini_overrides: &str) -> Result<(), SysError> {
    init_with_ini_file(ini_overrides, None)
}

/// Like [`init`], optionally choosing the main php.ini before PHP scans
/// additional ini files and applies the inline overrides.
pub fn init_with_ini_file(ini_overrides: &str, ini_file: Option<&Path>) -> Result<(), SysError> {
    let ini = CString::new(ini_overrides)?;
    let file = ini_file
        .map(|p| CString::new(p.as_os_str().as_encoded_bytes()))
        .transpose()?;
    let owner = OWNER
        .get_or_init(|| {
            let path = file.as_ref().map_or(std::ptr::null(), |f| f.as_ptr());
            // SAFETY: exactly one initializer. Both inputs live through the
            // call, and the shim copies them into engine-owned storage.
            if unsafe {
                phrust_php_init(ini.as_ptr(), path, NATIVE_REQUESTS.load(Ordering::Relaxed))
            } != 0
            {
                return Err(SysError::Init);
            }
            PHASE.set(Phase::Idle);
            if is_zts() {
                *ZTS_RUNNING.write().unwrap() = true;
            }
            Ok(thread::current().id())
        })
        .as_ref()
        .map_err(Clone::clone)?;
    if *owner != thread::current().id() {
        return Err(SysError::WrongThread);
    }
    if PHASE.get() == Phase::Stopped {
        return Err(SysError::Lifecycle);
    }
    Ok(())
}

/// Pause the open PHP request's timer when bootstrap has finished.
pub fn prepare_fork() -> Result<(), SysError> {
    require(Phase::Active)?;
    // SAFETY: this thread has an active request and the shim catches bailouts.
    if unsafe { phrust_php_prepare_fork() } == 0 {
        return Err(SysError::Fatal);
    }
    Ok(())
}

/// Refresh PHP's process-local state in a freshly forked zygote child.
/// The single-threaded parent may have left a PHP request open for reuse.
pub fn after_fork() -> Result<(), SysError> {
    if !matches!(PHASE.get(), Phase::Idle | Phase::Active) {
        return Err(SysError::Lifecycle);
    }
    if !matches!(OWNER.get(), Some(Ok(id)) if *id == thread::current().id()) {
        return Err(SysError::WrongThread);
    }
    // SAFETY: PHP is initialized and this is its owning thread. The shim
    // preserves any active request's bailout target during initialization.
    if unsafe { phrust_php_after_fork() } == 0 {
        return Err(SysError::Init);
    }
    Ok(())
}

/// Stops the PHP engine after the last request.
pub fn shutdown() {
    require(Phase::Idle).expect("shutdown requires an idle PHP engine");
    assert!(matches!(OWNER.get(), Some(Ok(id)) if *id == thread::current().id()));
    *ZTS_RUNNING.write().unwrap() = false;
    PHASE.set(Phase::Stopped);
    // SAFETY: the owner initialized PHP and ended all requests.
    unsafe { phrust_php_shutdown() }
}

/// Whether the linked PHP library supports per-thread interpreters.
pub fn is_zts() -> bool {
    // SAFETY: this only queries a build-time constant.
    unsafe { phrust_php_zts() != 0 }
}

static NATIVE_REQUESTS: AtomicBool = AtomicBool::new(false);

/// Select callback input before booting PHP. Each zygote boots independently.
pub fn set_native_requests(enabled: bool) {
    NATIVE_REQUESTS.store(enabled, Ordering::Relaxed);
}

static RECYCLE_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Configure process-wide resident worker recycling before starting workers.
pub fn set_worker_recycle_limit(mib: Option<usize>) {
    RECYCLE_BYTES.store(mib.unwrap_or(0).saturating_mul(1 << 20), Ordering::Relaxed);
}

/// Start a wall-clock budget on the current ZTS worker.
pub fn arm_worker_deadline(seconds: u32) {
    // SAFETY: updates only this thread's atomic deadline.
    unsafe { phrust_arm_deadline(seconds) }
}

/// Signal expired workers and count those that haven't returned to PHP yet.
pub fn poll_worker_deadlines() -> usize {
    // SAFETY: registry membership pins each atomic flag until detach.
    unsafe { phrust_poll_deadlines() }
}

/// One ZTS attachment per OS thread. The read guard prevents engine
/// shutdown and cannot move to another thread. Repeated attachment can
/// retain process-global resources in extensions such as OpenSSL.
pub struct WorkerThread {
    _running: std::sync::RwLockReadGuard<'static, bool>,
}

impl WorkerThread {
    /// Attach a cold thread to an initialized ZTS engine.
    pub fn attach() -> Result<Self, SysError> {
        require(Phase::Cold)?;
        if !is_zts() {
            return Err(SysError::RequiresZts);
        }
        let running = ZTS_RUNNING.read().unwrap();
        if !*running {
            return Err(SysError::Lifecycle);
        }
        // SAFETY: a cold thread, a ZTS build and a live, initialized engine.
        unsafe { phrust_thread_start() };
        PHASE.set(Phase::Idle);
        Ok(Self { _running: running })
    }

    /// Boot a worker inside a fresh PHP request and tear down its PHP heap,
    /// persistent handles and request buffers before returning.
    pub fn run(
        &mut self,
        script: &str,
        next: impl FnMut() -> Option<RequestInfo> + 'static,
        finish: impl FnMut(ResponseParts) + 'static,
    ) -> Result<(), SysError> {
        let mut next = next;
        self.run_http(script, move |_| next().map(WorkerRequest::from), finish)
    }

    /// Like `run`, allowing the worker to select a request representation at pickup.
    pub fn run_http(
        &mut self,
        script: &str,
        next: impl FnMut(RequestFormat) -> Option<WorkerRequest> + 'static,
        finish: impl FnMut(ResponseParts) + 'static,
    ) -> Result<(), SysError> {
        require(Phase::Idle)?;
        let result = run_http_worker(script, next, finish);
        let clean = PHASE.get() != Phase::Active || end_request();
        // SAFETY: the PHP request has ended on its owning thread.
        unsafe { phrust_thread_reset() };
        REQUEST.set(RequestState::default());
        let _ = take_output();
        result.and(if clean { Ok(()) } else { Err(SysError::Fatal) })
    }
}

impl Drop for WorkerThread {
    fn drop(&mut self) {
        if PHASE.get() == Phase::Active {
            end_request();
            // SAFETY: a caller started a PHP request outside run().
            unsafe { phrust_thread_reset() };
        }
        // SAFETY: detach on the owning thread before dropping the read guard.
        unsafe { phrust_thread_stop() };
        PHASE.set(Phase::Cold);
    }
}

/// Run one worker on a dedicated thread, then detach.
pub fn run_worker_thread(
    script: &str,
    next: impl FnMut() -> Option<RequestInfo> + 'static,
    finish: impl FnMut(ResponseParts) + 'static,
) -> Result<(), SysError> {
    WorkerThread::attach()?.run(script, next, finish)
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
    require(Phase::Idle)?;
    // SAFETY: valid after a successful `init`.
    if unsafe { phrust_request_startup() } == 0 {
        PHASE.set(Phase::Active);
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
    require(Phase::Active)?;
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
    end_request();
}

fn end_request() -> bool {
    require(Phase::Active).expect("PHP request required on the owning thread");
    // SAFETY: valid after `request_startup`.
    let success = unsafe { phrust_request_shutdown() } != 0;
    PHASE.set(Phase::Idle);
    success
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
            let mut state = state.borrow_mut();
            state.header_bytes = state.header_bytes.saturating_add(text.len());
            if state.header_bytes > 256 * 1024 || state.headers.len() >= 1024 {
                state.overflow = true;
            } else {
                state
                    .headers
                    .push((name.trim().to_owned(), value.trim().to_owned()));
            }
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

impl RequestInfo {
    /// Like [`begin_request`], transferring the body into the SAPI.
    pub fn begin(mut self) -> Result<(), SysError> {
        let body = std::mem::take(&mut self.body);
        begin_with_body(&self, body)
    }

    /// Like [`serve_isolated`], transferring the body into the SAPI.
    pub fn serve_isolated(mut self, script: &str) -> Result<ResponseParts, SysError> {
        let body = std::mem::take(&mut self.body);
        serve_with_body(&self, body, script)
    }
}

/// What PHP produced for a request.
#[derive(Debug)]
pub struct ResponseParts {
    /// A fatal PHP error or failed cleanup requires retiring this child.
    pub failed: bool,
    /// Send the complete reply, then retire this worker normally.
    pub recycle: bool,
    /// Status code.
    pub status: u16,
    /// Response headers.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
}

/// Prepares the engine to serve `info`, reusing the already-booted heap.
///
/// This cycles SAPI-side state only. It never calls `php_request_shutdown`,
/// which would free the request arena and destroy the booted application —
/// see `docs/internals/warm-request-mechanism.md`.
pub fn begin_request(info: &RequestInfo) -> Result<(), SysError> {
    begin_with_body(info, info.body.clone())
}

fn begin_with_body(info: &RequestInfo, body: Vec<u8>) -> Result<(), SysError> {
    begin_with_input(info, body, None)
}

fn begin_with_input(
    info: &RequestInfo,
    body: Vec<u8>,
    native: Option<&NativeInput>,
) -> Result<(), SysError> {
    require(Phase::Active)?;
    // Discard the previous request's SAPI state before installing the new one.
    // SAFETY: valid inside an open request.
    if unsafe { phrust_sapi_deactivate() } == 0 {
        return Err(SysError::Fatal);
    }

    install_input(info, body, native);
    let _ = take_output();

    // SAFETY: request info must be in place before `sapi_activate` sets up POST
    // reading, and superglobals are rebuilt from both. Guarded on the C side:
    // building superglobals allocates, and a bailout here would otherwise
    // longjmp through these Rust frames without unwinding them.
    if unsafe { phrust_activate_request() } == 0 {
        return Err(SysError::Fatal);
    }

    Ok(())
}

/// How a request ends, which decides whether PHP's shutdown sequence runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestEnd {
    /// The child will serve more requests, so the warm heap must survive.
    ///
    /// PHP's request shutdown is **not** run: it would free the request arena
    /// and destroy the booted application. The shim closes active sessions
    /// and flushes output explicitly. See `docs/internals/warm-request-mechanism.md`.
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
    serve_with_body(info, info.body.clone(), script)
}

fn serve_with_body(
    info: &RequestInfo,
    body: Vec<u8>,
    script: &str,
) -> Result<ResponseParts, SysError> {
    require(Phase::Idle)?;
    install_request(info, body);
    request_startup()?;
    let _ = take_output();

    let executed = execute_file(script);
    let mut parts = finish_request(RequestEnd::Final);
    match executed {
        Ok(_) => {}
        Err(SysError::Fatal | SysError::Execute) => parts.mark_failed(),
        Err(other) => return Err(other),
    }
    Ok(parts)
}

impl ResponseParts {
    /// A PHP error can occur after writing a partial response. We still own
    /// the buffer, so it is safe to replace the response before sending it.
    pub fn mark_failed(&mut self) {
        self.failed = true;
        if self.status < 400 {
            self.status = 500;
        }
        self.headers = vec![("content-type".into(), "text/plain; charset=utf-8".into())];
        self.body = b"Internal Server Error".to_vec();
    }
}

/// Points PHP at this request without starting or cycling anything.
fn install_request(info: &RequestInfo, body: Vec<u8>) {
    install_input(info, body, None);
}

fn install_input(info: &RequestInfo, body: Vec<u8>, native: Option<&NativeInput>) {
    REQUEST.with(|state| {
        let mut state = state.borrow_mut();
        state.body = body;
        let RequestState { buffers, body, .. } = &mut *state;
        buffers.install(info, body, native);
        state.body_read = 0;
        state.overflow = false;
        state.header_bytes = 0;
        state.status = 200;
        state.headers.clear();
    });
}

/// Flushes output and collects the status, headers and body PHP produced.
pub fn finish_request(end: RequestEnd) -> ResponseParts {
    require(Phase::Active).expect("PHP request required on the owning thread");
    let failed = match end {
        // SAFETY: both are valid inside an open request.
        RequestEnd::Reuse => unsafe { phrust_finish_request_output() == 0 },
        RequestEnd::Final => !end_request(),
    };
    let body = take_output();
    REQUEST.with(|state| {
        let mut state = state.borrow_mut();
        let mut parts = ResponseParts {
            failed,
            recycle: false,
            status: state.status,
            headers: std::mem::take(&mut state.headers),
            body,
        };
        if state.overflow {
            eprintln!("phrust: PHP exceeded the response body or header limit");
        }
        if failed || state.overflow {
            parts.mark_failed();
        }
        parts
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
    failed: bool,
    /// Blocks until the next request arrives, or `None` when the child retires.
    next: Box<dyn FnMut(RequestFormat) -> Option<WorkerRequest>>,
    /// Sends the response the handler produced.
    finish: Box<dyn FnMut(ResponseParts)>,
}

/// Invoked by `phrust_handle_request()` before calling the handler.
///
/// # Safety
/// Called only by the C shim, from inside a worker script.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn phrust_rs_worker_next_request(native: bool) -> c_int {
    let format = if native {
        RequestFormat::Native
    } else {
        RequestFormat::Cgi
    };
    // "No bridge installed" means the script called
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
            .and_then(|bridge| (bridge.next)(format))
    });

    match info {
        Some(mut input) => {
            // Reject native calls on embedders that only supply CGI data.
            let body = std::mem::take(&mut input.info.body);
            if input.native.is_some() != native
                || begin_with_input(&input.info, body, input.native.as_ref()).is_err()
            {
                WORKER.with(|worker| {
                    if let Some(bridge) = worker.borrow_mut().as_mut() {
                        bridge.failed = true;
                    }
                });
                return -2;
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
pub unsafe extern "C" fn phrust_rs_worker_finish(failed: c_int) -> c_int {
    let mut parts = finish_request(RequestEnd::Reuse);
    if failed != 0 {
        parts.mark_failed();
    }
    let limit = RECYCLE_BYTES.load(Ordering::Relaxed);
    // SAFETY: still in the worker script, after flushing all request buffers.
    parts.recycle = limit != 0 && !parts.failed && unsafe { phrust_php_heap() } >= limit;
    let retire = if parts.recycle {
        -1
    } else {
        i32::from(parts.failed)
    };
    WORKER.with(|worker| {
        if let Some(bridge) = worker.borrow_mut().as_mut() {
            bridge.failed |= parts.failed;
            (bridge.finish)(parts);
        }
    });
    retire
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
    let mut next = next;
    run_http_worker(script, move |_| next().map(WorkerRequest::from), finish)
}

/// Run a worker whose PHP entry point selects CGI or native input for each call.
pub fn run_http_worker(
    script: &str,
    next: impl FnMut(RequestFormat) -> Option<WorkerRequest> + 'static,
    finish: impl FnMut(ResponseParts) + 'static,
) -> Result<(), SysError> {
    require(Phase::Idle)?;
    // Install the worker marker before startup so PHP builds the initial
    // superglobals under its own bailout guard, just as in request-cycle.
    install_request(
        &RequestInfo {
            method: "GET".to_owned(),
            uri: String::new(),
            query: String::new(),
            content_type: None,
            cookies: None,
            server_vars: vec![("PHRUST_WORKER".to_owned(), "1".to_owned())],
            body: Vec::new(),
        },
        Vec::new(),
    );
    request_startup()?;
    let _ = take_output();
    WORKER.with(|worker| {
        *worker.borrow_mut() = Some(WorkerBridge {
            failed: false,
            next: Box::new(next),
            finish: Box::new(finish),
        });
    });

    let result = execute_file(script).map(|_| ());
    let failed = WORKER.with(|worker| {
        worker
            .borrow_mut()
            .take()
            .is_some_and(|bridge| bridge.failed)
    });
    if failed { Err(SysError::Fatal) } else { result }
}
