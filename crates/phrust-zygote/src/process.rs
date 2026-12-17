//! Process-tree hygiene: making sure no part of the tree outlives its parent.
//!
//! phrust runs three levels of process — master, zygote, children — and a
//! child that outlives its parent is never harmless here: it can no longer
//! receive a request, but it still holds a full copy of the warm heap.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};

/// Arranges for the calling process to be killed when its parent dies.
///
/// `parent` is the pid the caller expects; if the parent has already died by
/// the time this runs, the parent-death signal would never arrive, so the
/// process exits immediately instead.
///
/// # Safety
/// Async-signal-safe, so it is valid between `fork` and `exec`.
unsafe fn die_with_parent(parent: u32) -> std::io::Result<()> {
    // SAFETY: prctl with PR_SET_PDEATHSIG takes a signal number and touches no
    // memory owned by the caller.
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // The parent may have died in the window before the call above, in which
    // case no signal is coming.
    // SAFETY: getppid cannot fail and takes no arguments.
    if unsafe { libc::getppid() } as u32 != parent {
        // SAFETY: terminates this process immediately, which is the intent.
        unsafe { libc::_exit(1) };
    }
    Ok(())
}

/// Spawns a zygote process that leads its own process group and dies with its
/// parent.
///
/// The process group lets the whole worker tree be removed in one call; the
/// parent-death signal means a master that is killed outright does not leak it.
pub fn spawn_zygote(
    executable: &Path,
    args: &[OsString],
    env: &[(String, String)],
) -> std::io::Result<Child> {
    let parent = std::process::id();
    let mut command = Command::new(executable);
    command.args(args).process_group(0);
    // Per-pool environment. An application that binds an area for the life of a
    // worker is told which one here, because there is nowhere later to say it:
    // the pool is already running by the time a request arrives.
    for (name, value) in env {
        command.env(name, value);
    }

    // SAFETY: the closure runs in the forked child before exec and calls only
    // async-signal-safe functions.
    unsafe {
        command.pre_exec(move || die_with_parent(parent));
    }
    command.spawn()
}

/// Restore the parent-death signal and PHP's process-specific state before
/// the child serves traffic. A fork clears the signal and POSIX timers.
pub(crate) fn initialize_child(zygote: u32) {
    // SAFETY: called in a freshly forked child, before anything else runs.
    let _ = unsafe { die_with_parent(zygote) };
    if let Err(error) = phrust_php::after_fork() {
        eprintln!("phrust child: PHP initialization after fork failed: {error}");
        // SAFETY: leave the zygote's inherited shutdown handlers untouched.
        unsafe { libc::_exit(1) }
    }
}

/// Kills a process group, used to clean up a dead zygote's forked children.
///
/// Failures are ignored: an already-dead group is exactly the outcome wanted.
pub fn terminate_process_group(pgid: u32) {
    // SAFETY: `kill` with a negative pid targets a process group. The value
    // comes from a process the caller spawned, and an invalid group is simply
    // an ignored error.
    unsafe { libc::kill(-(pgid as i32), libc::SIGKILL) };
}

/// Process-local wall-clock deadline, independent of PHP's CPU timer.
/// Only armed in the serving child. The kernel deletes the timer on exit
/// and never transfers it to a replacement or to a forked process.
pub(crate) struct Watchdog(libc::timer_t);

impl Watchdog {
    pub(crate) fn arm(seconds: u32) -> Self {
        // SAFETY: Linux accepts zero-initialized sigevent and itimerspec
        // structures. The signal has no pointer payload or userspace handler.
        unsafe {
            let mut event: libc::sigevent = std::mem::zeroed();
            event.sigev_notify = libc::SIGEV_SIGNAL;
            event.sigev_signo = libc::SIGKILL;
            let mut timer = std::ptr::null_mut();
            let mut spec: libc::itimerspec = std::mem::zeroed();
            spec.it_value.tv_sec = seconds.max(1).into();
            if libc::timer_create(libc::CLOCK_MONOTONIC, &mut event, &mut timer) != 0
                || libc::timer_settime(timer, 0, &spec, std::ptr::null_mut()) != 0
            {
                eprintln!(
                    "phrust: cannot arm request watchdog: {}",
                    std::io::Error::last_os_error()
                );
                libc::_exit(1);
            }
            Self(timer)
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        // SAFETY: this guard uniquely owns a successfully created timer.
        unsafe {
            libc::timer_delete(self.0);
        }
    }
}
