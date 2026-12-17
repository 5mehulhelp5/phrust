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
    /// A script path could not be resolved to an absolute path.
    #[error("cannot resolve script path {path}: {source}")]
    Script {
        /// The path as given.
        path: String,
        /// Why it could not be resolved.
        source: std::io::Error,
    },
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
        Self::boot_with_ini_file(ini_overrides, None)
    }

    /// Starts PHP with an optional main configuration file and startup
    /// overrides. As with [`Self::boot`], only the first call configures PHP.
    pub fn boot_with_ini_file(
        ini_overrides: &str,
        ini_file: Option<&Path>,
    ) -> Result<&'static Interpreter, PhpError> {
        phrust_sys::init_with_ini_file(ini_overrides, ini_file)?;
        Ok(ENGINE.get_or_init(|| Interpreter { _private: () }))
    }

    /// Begins a PHP request.
    ///
    /// Dropping the guard ends the request. [`Request::prepare_fork`] and
    /// [`Request::leak`] explicitly keep it open.
    pub fn begin_request(&self) -> Result<Request<'_>, PhpError> {
        phrust_sys::request_startup()?;
        // Discard anything the engine emitted during startup.
        let _ = phrust_sys::take_output();
        Ok(Request {
            engine: self,
            active: true,
            _thread: std::marker::PhantomData,
        })
    }
}

/// An in-flight PHP request. Ends the request on drop.
#[derive(Debug)]
pub struct Request<'a> {
    #[allow(dead_code)]
    engine: &'a Interpreter,
    active: bool,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl Request<'_> {
    /// Compiles and executes a script, returning everything it wrote.
    pub fn execute(&mut self, path: &Path) -> Result<Vec<u8>, PhpError> {
        execute_in_current_request(path)
    }

    /// Leave the booted application open and pause PHP's timer while the
    /// zygote supervises children. Each child starts a fresh request budget.
    pub fn prepare_fork(self) -> Result<(), PhpError> {
        phrust_sys::prepare_fork()?;
        self.leak();
        Ok(())
    }

    /// Keeps the PHP request open after this guard goes away.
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
    // `php_execute_script()` chdirs into the script's own directory *before*
    // opening it (matching php-fpm, which real applications depend on). A
    // relative path is therefore resolved twice and fails to open. Resolving
    // to an absolute path here makes relative paths work and keeps the chdir
    // behaviour applications expect.
    let absolute = path.canonicalize().map_err(|source| PhpError::Script {
        path: path.display().to_string(),
        source,
    })?;
    let path_str = absolute
        .to_str()
        .ok_or_else(|| PhpError::Path(absolute.display().to_string()))?;
    // Discard output from any previous script in this request.
    let _ = phrust_sys::take_output();
    let _ = phrust_sys::execute_file(path_str)?;
    Ok(phrust_sys::take_output())
}
