//! The zygote: the process that owns the PHP engine and forks the children.
//!
//! What it prepares before forking depends on the pool's [`Isolation`] model.
//! Under [`Isolation::ForkPerRequest`] it boots the application and leaves the
//! request open, so children inherit a warm heap. Under [`Isolation::Worker`]
//! it boots nothing, because each child tears its own requests down and would
//! free anything prepared here.

use std::convert::Infallible;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use phrust_php::Interpreter;

use crate::isolation::Isolation;

/// How the zygote should boot and how many children it should keep.
#[derive(Debug, Clone)]
pub struct ZygoteConfig {
    /// Newline-separated PHP ini overrides.
    pub ini: String,
    /// Script executed once, before any fork. Its state is what children inherit.
    pub boot_script: Option<PathBuf>,
    /// Script executed for each request in single-handler mode.
    pub handler_script: PathBuf,
    /// Script that boots the application and loops, under [`Isolation::Worker`].
    pub worker_script: Option<PathBuf>,
    /// Document root, when the master resolves scripts per request.
    pub docroot: Option<PathBuf>,
    /// Unix socket children accept connections on.
    pub socket_path: PathBuf,
    /// Socket held open by each child after it enters the accept loop.
    pub ready_socket: Option<PathBuf>,
    /// Maximum wall-clock time allowed per PHP request in seconds.
    pub request_timeout: u32,
    /// Address each child binds itself, with `SO_REUSEPORT`.
    ///
    /// When set, the master is not in the request path at all: the kernel hands
    /// each connection to a child directly. Only meaningful under
    /// [`Isolation::Worker`], where the application does its own routing.
    pub direct_listen: Option<std::net::SocketAddr>,
    /// Boot the worker script in the zygote and fork children into it.
    ///
    /// Under [`Isolation::Worker`] the application otherwise boots once per
    /// child. With this on, the zygote runs the worker script itself up to the
    /// point where it first asks for a request, and forks there: every child
    /// resumes inside that call with the application already built, sharing it
    /// copy-on-write, and a recycled child costs a `fork()` rather than a
    /// bootstrap.
    pub preboot: bool,
    /// Front controller filename, for a child resolving its own requests.
    pub index: String,
    /// How a self-serving child turns paths into scripts.
    pub routing: phrust_routing::Routing,
    /// Number of children kept alive.
    pub children: usize,
    /// Requests a child serves before exiting. `0` means never recycle.
    pub requests_per_child: u32,
    /// How one request is isolated from the next.
    pub isolation: Isolation,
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
    /// A configured path could not be resolved.
    #[error("{role} {path}: {source}")]
    UnreadablePath {
        /// What the path was configured as: "worker script", "document root".
        role: &'static str,
        /// The path as the operator wrote it, so it can be recognised.
        path: String,
        /// What the filesystem said.
        source: std::io::Error,
    },
    /// A boot script was given under a model that cannot keep what it builds.
    #[error(
        "a boot script only works under fork-per-request, not {0}: PHP's request \
         shutdown frees whatever it builds, so it would be run and discarded. \
         Remove php.boot, or set pool.mode = \"fork-per-request\". To keep an \
         application booted across requests, use worker mode instead"
    )]
    BootScriptUnusable(&'static str),
    /// Worker mode was selected without a script to drive the loop.
    #[error(
        "worker mode needs a worker script: the application boots it once and \
         loops on phrust_handle_request(). Set php.worker in the config, or use \
         request-cycle mode"
    )]
    MissingWorkerScript,
}

/// Runs the zygote. Never returns under normal operation.
///
/// # Threading
/// The calling process **must** be single-threaded. `fork()` in a multithreaded
/// process copies only the calling thread, leaving any lock held by another
/// thread permanently locked in the child. phrust's entire design depends on
/// this function running in a process that has never started a thread.
pub fn run(config: ZygoteConfig) -> Result<Infallible, ZygoteError> {
    run_with_ini_file(config, None)
}

/// Runs a zygote with an optional primary PHP configuration file.
/// The single-threaded startup contract of [`run`] applies here too.
pub fn run_with_ini_file(
    mut config: ZygoteConfig,
    ini_file: Option<&Path>,
) -> Result<Infallible, ZygoteError> {
    resolve_paths(&mut config)?;

    let engine = Interpreter::boot_with_ini_file(&config.ini, ini_file)?;
    prepare_children(engine, &config)?;

    // Binding confirms zygote startup. Serving children report separately.
    let _ = std::fs::remove_file(&config.socket_path);
    let listener = UnixListener::bind(&config.socket_path)?;

    tracing::info!(
        isolation = config.isolation.name(),
        children = config.children,
        requests_per_child = config.requests_per_child,
        preboot = config.preboot,
        socket = %config.socket_path.display(),
        "zygote socket bound"
    );

    if config.preboot && config.isolation.needs_worker_script() {
        // The zygote runs the worker script itself. PHP boots the application
        // and asks for its first request, and the pool is forked from inside
        // that call — see `preboot`. The zygote never returns from it, so
        // anything reaching the line below is a child whose loop has ended.
        let code = crate::child::serve(&listener, &config);
        // `_exit`, not `exit`, for the same reason `spawn_child` uses it: a
        // child must not run atexit handlers or PHP's module shutdown, which
        // belong to the process that started the engine.
        // SAFETY: always sound; terminates this process immediately.
        unsafe { libc::_exit(code) }
    }

    let mut started = std::collections::HashMap::new();
    for _ in 0..config.children {
        started.insert(spawn_child(&listener, &config)?, std::time::Instant::now());
    }

    supervise(&listener, &config, started)
}

/// Makes every configured path absolute.
///
/// `php_execute_script` chdirs into a script's own directory before opening it,
/// so a relative path is resolved twice and fails. Doing this once here also
/// keeps it off the request path.
fn resolve_paths(config: &mut ZygoteConfig) -> Result<(), ZygoteError> {
    // Each of these names what it was resolving. They used to map into
    // ZygoteError::Socket, so a worker script that had been moved or deleted
    // was reported as "worker socket: No such file or directory" — an error
    // about the wrong subsystem entirely, pointing at no file.
    config.handler_script = resolve(&config.handler_script, "handler script")?;
    if let Some(docroot) = &config.docroot {
        config.docroot = Some(resolve(docroot, "document root")?);
    }
    if let Some(worker) = &config.worker_script {
        config.worker_script = Some(resolve(worker, "worker script")?);
    }
    if config.isolation.needs_worker_script() && config.worker_script.is_none() {
        return Err(ZygoteError::MissingWorkerScript);
    }
    Ok(())
}

/// Resolves one configured path, saying which one it was if it cannot be.
fn resolve(path: &std::path::Path, role: &'static str) -> Result<PathBuf, ZygoteError> {
    path.canonicalize()
        .map_err(|source| ZygoteError::UnreadablePath {
            role,
            path: path.display().to_string(),
            source,
        })
}

/// Prepares whatever the children are going to inherit.
///
/// This is the whole of the difference between the two isolation models on the
/// zygote's side: one leaves a booted application behind, the other leaves
/// nothing.
fn prepare_children(
    engine: &'static Interpreter,
    config: &ZygoteConfig,
) -> Result<(), ZygoteError> {
    if !config.isolation.keeps_warm_heap() {
        if config.boot_script.is_some() {
            // Refusing beats warning. A boot script is how the operator says
            // "the application is expensive to build"; running anyway under a
            // model that discards it means every request pays that cost while
            // the log says everything is fine. Worse, a *broken* boot script
            // would never be executed and so never reported.
            return Err(ZygoteError::BootScriptUnusable(config.isolation.name()));
        }
        return Ok(());
    }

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
        if let Some(report) = crate::fdcheck::sockets_opened_between("boot script", &before, &after)
        {
            return Err(ZygoteError::BootOpenedSockets(report));
        }
    }

    // Deliberate: the request stays open so children fork into a live, warm
    // interpreter. See docs/internals/fork-model.md.
    request.leak();
    Ok(())
}

/// How long to wait before calling `wait()` again after it failed for a reason
/// other than a signal. Short, because the pool is one child down until it
/// succeeds, and any wait at all is only to stop a broken call spinning a core.
const WAIT_RETRY_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// A resident child that lived at least this long was serving, not crash-looping.
const RESIDENT_CHILD_LIFETIME: std::time::Duration = std::time::Duration::from_secs(1);

/// Immediate exits tolerated before the zygote starts pausing between forks.
///
/// Not zero: a worker legitimately retires at `requests_per_child`, and a burst
/// of those at once should not be read as a crash.
const CRASH_LOOP_AFTER: u32 = 5;

/// Longest pause between replacement attempts once it is clear something is wrong.
const CRASH_LOOP_MAX_PAUSE: std::time::Duration = std::time::Duration::from_secs(2);

/// How long to pause before replacing a resident child, given how many in a row
/// have exited immediately.
///
/// The point is not to fix the crash loop — nothing here can — but to stop it
/// consuming a core and filling the log while it happens, so the operator sees
/// the worker script's own error rather than a wall of restarts.
fn crash_loop_pause(immediate_exits: u32) -> std::time::Duration {
    let Some(over) = immediate_exits.checked_sub(CRASH_LOOP_AFTER) else {
        return std::time::Duration::ZERO;
    };
    let pause =
        std::time::Duration::from_millis(50).saturating_mul(2u32.saturating_pow(over.min(6)));
    pause.min(CRASH_LOOP_MAX_PAUSE)
}

/// How long to pause after a failed fork, given how many attempts have failed.
///
/// Bounded the same way and for the same reason: the retry is never abandoned,
/// because abandoning it ends the zygote and takes every remaining child with
/// it, so it must be cheap to keep trying indefinitely.
fn spawn_retry_pause(attempt: u32) -> std::time::Duration {
    let pause = std::time::Duration::from_millis(50)
        .saturating_mul(2u32.saturating_pow(attempt.saturating_sub(1).min(6)));
    pause.min(CRASH_LOOP_MAX_PAUSE)
}

/// Replaces children as they exit. Never returns under normal operation.
fn supervise(
    listener: &UnixListener,
    config: &ZygoteConfig,
    mut births: std::collections::HashMap<libc::pid_t, std::time::Instant>,
) -> Result<Infallible, ZygoteError> {
    let mut forks: u64 = 0;
    let mut fork_nanos: u128 = 0;

    // A child is *supposed* to be resident only under worker mode. Everywhere
    // else children exit constantly by design, so the churn check below would
    // throttle the server for doing exactly what it was configured to do.
    let resident = config.isolation == Isolation::Worker;
    let mut immediate_exits: u32 = 0;

    loop {
        let mut status: libc::c_int = 0;
        // SAFETY: `wait` writes only into `status`.
        let pid = unsafe { libc::wait(&mut status) };
        if pid < 0 {
            let error = std::io::Error::last_os_error();
            // Never fatal. Returning here ends the zygote, and every remaining
            // child carries PR_SET_PDEATHSIG — so one interrupted syscall would
            // kill a pool that is serving perfectly well. EINTR in particular
            // is not a failure at all, just a signal arriving mid-wait.
            if error.kind() != std::io::ErrorKind::Interrupted {
                tracing::error!(%error, "wait() failed; retrying");
                std::thread::sleep(WAIT_RETRY_PAUSE);
            }
            continue;
        }
        tracing::debug!(pid, status, "child exited; forking a replacement");

        // A resident child that lived no time at all is a crash loop, not
        // work: a worker script that returns before reaching its loop exits
        // immediately, and the zygote would re-fork it as fast as the kernel
        // allows, forever, while every request hung.
        let Some(birth) = births.remove(&pid) else {
            continue;
        };
        let planned = libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
        if resident && !planned && birth.elapsed() < RESIDENT_CHILD_LIFETIME {
            immediate_exits += 1;
            let pause = crash_loop_pause(immediate_exits);
            if !pause.is_zero() {
                tracing::error!(
                    immediate_exits,
                    pause_ms = pause.as_millis() as u64,
                    "worker children are exiting immediately; slowing down. The \
                     worker script is most likely returning before its request \
                     loop — check the log above for its output."
                );
                std::thread::sleep(pause);
            }
        } else {
            immediate_exits = 0;
        }

        // Under fork-per-request this rate is the throughput ceiling: the
        // zygote forks serially, so requests/second cannot exceed 1/fork_time.
        // Reported so the ceiling is visible rather than inferred.
        let started = std::time::Instant::now();
        // Retried rather than propagated, for the reason above: giving up here
        // takes the whole pool down with the zygote, so a transient EAGAIN
        // under a container's pids limit would cost every child mid-request.
        let mut attempt: u32 = 0;
        let replacement = loop {
            match spawn_child(listener, config) {
                Ok(pid) => break pid,
                Err(error) => {
                    attempt += 1;
                    tracing::error!(%error, attempt, "cannot fork a replacement child; retrying");
                    std::thread::sleep(spawn_retry_pause(attempt));
                }
            }
        };
        births.insert(replacement, std::time::Instant::now());
        fork_nanos += started.elapsed().as_nanos();
        forks += 1;
        if forks.is_multiple_of(200) {
            let mean_us = fork_nanos as f64 / forks as f64 / 1000.0;
            tracing::debug!(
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
