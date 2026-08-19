//! Raw FFI surface over the phrust C shim.
//!
//! Everything version-sensitive about PHP lives in `shim.c`, so this module
//! declares roughly ten stable functions rather than thousands of generated
//! bindings. Nothing here is safe to call concurrently: PHP's engine state is
//! process-global and phrust's children are single-threaded by design.
#![warn(missing_docs)]

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int};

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
    /// A PHP fatal error or `exit()` unwound the engine.
    #[error("PHP bailed out (fatal error or exit)")]
    Bailout,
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
}

thread_local! {
    /// Output written by PHP since the last [`take_output`].
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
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

/// Compiles and executes a file inside the current request.
pub fn execute_file(path: &str) -> Result<(), SysError> {
    let c_path = CString::new(path)?;
    // SAFETY: `c_path` outlives the call; PHP copies the filename.
    match unsafe { phrust_execute_file(c_path.as_ptr()) } {
        0 => Ok(()),
        -2 => Err(SysError::Bailout),
        _ => Err(SysError::Execute),
    }
}

/// Ends the current PHP request.
pub fn request_shutdown() {
    // SAFETY: valid after `request_startup`.
    unsafe { phrust_request_shutdown() }
}
