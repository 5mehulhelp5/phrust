//! Booting the application in the zygote, and forking the pool into it.
//!
//! Worker mode without this boots the application once *per child*. Four
//! workers hold four independent copies of the container, and a child recycled
//! for isolation pays the whole bootstrap again — on Magento, roughly a second
//! of a worker being unavailable, repeatedly. That is what a threaded server
//! has to do, because it cannot fork; it is not what a forking one has to do.
//!
//! With `pool.preboot` the zygote runs the worker script itself. PHP builds the
//! application and then calls `phrust_handle_request()` for the first time —
//! which is precisely the moment the application is ready and no request state
//! exists yet. [`fork_pool_here`] is called from inside that request source, so
//! every child is forked at exactly that point and resumes inside the same
//! call, with the application already built and shared copy-on-write.
//!
//! Two consequences, and the second is the one that matters:
//!
//! - N workers cost one application plus what each of them dirties.
//! - Recycling a worker costs a `fork()` rather than a bootstrap, so asking for
//!   *more* isolation gets cheaper instead of more expensive.
//!
//! The cost is that a worker script now inherits the boot script's rule: it
//! must not open a network connection, because every child would share that one
//! socket and their protocol streams would interleave. This is why the option
//! is off by default.

use std::time::Duration;

/// Which side of the fork a process is on.
///
/// There is deliberately no `Zygote` variant. The zygote never returns from
/// [`fork_pool_here`], so the only value a caller can observe is `Child` — and
/// anything after that call is therefore running in a child.
pub(crate) enum Role {
    /// A forked child, holding the application the zygote built.
    Child,
}

/// Forks the worker pool at the point the application finished booting.
///
/// Returns only in a child. The zygote stays inside this call for the life of
/// the process: it waits for a child to exit and forks a replacement, which is
/// what makes a recycle cost a fork rather than a boot.
pub(crate) fn fork_pool_here(children: usize) -> Role {
    let zygote = std::process::id();

    for _ in 0..children {
        if let Some(role) = fork_one(zygote) {
            return role;
        }
    }

    tracing::info!(children, "zygote pre-booted; children forked into it");

    loop {
        let mut status: libc::c_int = 0;
        // SAFETY: `wait` writes only into `status`.
        let pid = unsafe { libc::wait(&mut status) };
        if pid < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            // No children left to wait for should not happen while the pool is
            // meant to be full, but spinning on it would burn a core.
            eprintln!("phrust zygote: wait failed: {error}");
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        tracing::debug!(pid, status, "worker exited; forking a replacement");
        if let Some(role) = fork_one(zygote) {
            return role;
        }
    }
}

/// Forks one child. `Some(Role::Child)` in the child, `None` in the zygote.
///
/// Retries a failed fork rather than returning, because giving up here would
/// silently run the pool one worker short for the life of the process.
fn fork_one(zygote: u32) -> Option<Role> {
    loop {
        // SAFETY: the zygote is single-threaded, which is the precondition that
        // makes `fork()` sound and the reason nothing here may start a thread.
        match unsafe { libc::fork() } {
            0 => {
                // A child orphaned by its zygote can never receive another
                // request but would hold a full copy of the application.
                crate::process::die_with_zygote(zygote);
                return Some(Role::Child);
            }
            -1 => {
                eprintln!(
                    "phrust zygote: fork failed: {}",
                    std::io::Error::last_os_error()
                );
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => return None,
        }
    }
}

/// Whether a worker's request source should fork the pool before its first
/// request.
///
/// Returns a one-shot latch: true once, then false for the life of the process.
/// The first call to a worker's request source is the boot boundary; every call
/// after it is a real request arriving in a child.
pub(crate) struct Once(bool);

impl Once {
    /// Armed when `preboot` is on, already spent otherwise.
    pub(crate) fn new(armed: bool) -> Self {
        Self(armed)
    }

    /// True exactly once, if armed.
    pub(crate) fn take(&mut self) -> bool {
        std::mem::replace(&mut self.0, false)
    }
}
