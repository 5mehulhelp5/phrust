//! A safe handle to the process-global PHP engine.

use std::path::Path;
use std::sync::OnceLock;

/// Errors from the PHP engine, wrapped for callers who never touch FFI.
#[derive(Debug, thiserror::Error)]
pub enum PhpError {
    /// The engine or a request failed to start, or a script failed.
    #[error(transparent)]
    Sys(#[from] phrust_sys::SysError),
    /// A script path was not valid UTF-8.
    #[error("script path is not valid UTF-8: {0}")]
    Path(String),
}

/// The PHP engine. There is exactly one per process, and it never shuts down
/// during normal operation: the zygote boots it, and children inherit it.
#[derive(Debug)]
pub struct Interpreter {
    _private: (),
}

static ENGINE: OnceLock<Interpreter> = OnceLock::new();

impl Interpreter {
    /// Starts the engine, or returns the already-running one.
    ///
    /// Must be called before any `fork()`. Repeated calls are safe and return
    /// the same handle; the ini overrides of later calls are ignored.
    pub fn boot(ini_overrides: &str) -> Result<&'static Interpreter, PhpError> {
        if let Some(engine) = ENGINE.get() {
            return Ok(engine);
        }
        phrust_sys::init(ini_overrides)?;
        Ok(ENGINE.get_or_init(|| Interpreter { _private: () }))
    }

    /// Begins a PHP request.
    ///
    /// The returned guard ends the request when dropped, unless [`Request::leak`]
    /// is called first.
    pub fn begin_request(&self) -> Result<Request<'_>, PhpError> {
        phrust_sys::request_startup()?;
        // Discard anything the engine emitted during startup.
        let _ = phrust_sys::take_output();
        Ok(Request {
            engine: self,
            active: true,
        })
    }
}

/// An in-flight PHP request. Ends the request on drop.
#[derive(Debug)]
pub struct Request<'a> {
    #[allow(dead_code)]
    engine: &'a Interpreter,
    active: bool,
}

impl Request<'_> {
    /// Compiles and executes a script, returning everything it wrote.
    pub fn execute(&mut self, path: &Path) -> Result<Vec<u8>, PhpError> {
        execute_in_current_request(path)
    }

    /// Keeps the PHP request open after this guard goes away.
    ///
    /// The zygote uses this deliberately: the request started to run the boot
    /// script must stay open so that forked children inherit a live, warm
    /// interpreter rather than a torn-down one.
    pub fn leak(mut self) {
        self.active = false;
    }
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        if self.active {
            phrust_sys::request_shutdown();
        }
    }
}

/// Executes a script inside the request that is already open.
///
/// This is what a forked child calls: the zygote left a request open so the
/// booted application would survive `fork()`, and the child continues inside it.
pub fn execute_in_current_request(path: &Path) -> Result<Vec<u8>, PhpError> {
    let path_str = path
        .to_str()
        .ok_or_else(|| PhpError::Path(path.display().to_string()))?;
    // Discard output from any previous script in this request.
    let _ = phrust_sys::take_output();
    phrust_sys::execute_file(path_str)?;
    Ok(phrust_sys::take_output())
}
