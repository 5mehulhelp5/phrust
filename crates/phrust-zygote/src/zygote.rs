//! The zygote: boots PHP once, then forks children that inherit the warm heap.

use std::convert::Infallible;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;

use phrust_php::Interpreter;

/// How the zygote should boot and how many children it should keep.
#[derive(Debug, Clone)]
pub struct ZygoteConfig {
    /// Newline-separated PHP ini overrides.
    pub ini: String,
    /// Script executed once, before any fork. Its state is what children inherit.
    pub boot_script: Option<PathBuf>,
    /// Script executed for each request in single-handler mode.
    pub handler_script: PathBuf,
    /// Document root, when the master resolves scripts per request.
    pub docroot: Option<PathBuf>,
    /// Unix socket children accept connections on.
    pub socket_path: PathBuf,
    /// Number of children kept alive.
    pub children: usize,
    /// Requests a child serves before exiting. `0` means unlimited.
    pub requests_per_child: u32,
}

/// Failures that prevent the zygote from running.
#[derive(Debug, thiserror::Error)]
pub enum ZygoteError {
    /// Binding or accepting on the worker socket failed.
    #[error("worker socket: {0}")]
    Socket(#[from] std::io::Error),
    /// PHP failed to start or the boot script failed.
    #[error("php: {0}")]
    Php(#[from] phrust_php::PhpError),
    /// `fork()` failed.
    #[error("fork failed: {0}")]
    Fork(std::io::Error),
    /// The boot script left sockets open, which children would share.
    #[error("{0}")]
    BootOpenedSockets(String),
}

/// Runs the zygote. Never returns under normal operation.
///
/// # Threading
/// The calling process **must** be single-threaded. `fork()` in a multithreaded
/// process copies only the calling thread, leaving any lock held by another
/// thread permanently locked in the child. phrust's entire design depends on
/// this function running in a process that has never started a thread.
pub fn run(mut config: ZygoteConfig) -> Result<Infallible, ZygoteError> {
    // Resolve the handler once. PHP's `php_execute_script` chdirs into the
    // script's directory before opening it, so a relative path would resolve
    // twice and fail; doing it here also keeps it off the request path.
    config.handler_script = config
        .handler_script
        .canonicalize()
        .map_err(ZygoteError::Socket)?;
    if let Some(docroot) = &config.docroot {
        config.docroot = Some(docroot.canonicalize().map_err(ZygoteError::Socket)?);
    }

    let engine = Interpreter::boot(&config.ini)?;
    let mut request = engine.begin_request()?;

    if let Some(boot_script) = &config.boot_script {
        let before = crate::fdcheck::open_descriptors();
        let output = request.execute(boot_script)?;
        let after = crate::fdcheck::open_descriptors();

        if !output.is_empty() {
            tracing::warn!(
                bytes = output.len(),
                "boot script produced output; it was discarded"
            );
        }

        // Refuse to serve rather than let every child share one connection.
        if let Some(report) = crate::fdcheck::sockets_opened_between(&before, &after) {
            return Err(ZygoteError::BootOpenedSockets(report));
        }
    }

    // Deliberate: the request stays open so children fork into a live,
    // warm interpreter. See docs/internals/fork-model.md.
    request.leak();

    // Bound *after* booting, so the socket appearing is a readiness signal
    // the master can wait on.
    let _ = std::fs::remove_file(&config.socket_path);
    let listener = UnixListener::bind(&config.socket_path)?;

    for _ in 0..config.children {
        spawn_child(&listener, &config)?;
    }
    tracing::info!(
        children = config.children,
        socket = %config.socket_path.display(),
        "zygote ready"
    );

    let mut forks: u64 = 0;
    let mut fork_nanos: u128 = 0;

    loop {
        let mut status: libc::c_int = 0;
        // SAFETY: `wait` writes only into `status`.
        let pid = unsafe { libc::wait(&mut status) };
        if pid < 0 {
            return Err(ZygoteError::Fork(std::io::Error::last_os_error()));
        }
        tracing::debug!(pid, status, "child exited; forking a replacement");
        // Fork cost is the throughput ceiling when a child serves one request:
        // the zygote forks serially, so requests/second cannot exceed
        // 1 / fork_time. Reported so that ceiling is visible rather than
        // inferred. See docs/benchmarks.md.
        let started = std::time::Instant::now();
        spawn_child(&listener, &config)?;
        fork_nanos += started.elapsed().as_nanos();
        forks += 1;
        if forks % 200 == 0 {
            let mean_us = fork_nanos as f64 / forks as f64 / 1000.0;
            tracing::info!(
                forks,
                mean_fork_us = format!("{mean_us:.0}"),
                ceiling_per_sec = format!("{:.0}", 1_000_000.0 / mean_us),
                "fork cost"
            );
        }
    }
}

fn spawn_child(listener: &UnixListener, config: &ZygoteConfig) -> Result<libc::pid_t, ZygoteError> {
    let zygote_pid = std::process::id();
    // SAFETY: this process is single-threaded, which is the precondition
    // documented on `run`.
    match unsafe { libc::fork() } {
        -1 => Err(ZygoteError::Fork(std::io::Error::last_os_error())),
        0 => {
            // A child orphaned by its zygote can never receive another request,
            // but would keep its copy of the warm heap alive indefinitely.
            crate::process::die_with_zygote(zygote_pid);
            let code = crate::child::serve(listener, config);
            // `_exit`, not `exit`: the child must not run atexit handlers or
            // PHP's module shutdown, which belong to the zygote.
            // SAFETY: always sound; terminates this process immediately.
            unsafe { libc::_exit(code) }
        }
        pid => Ok(pid),
    }
}
