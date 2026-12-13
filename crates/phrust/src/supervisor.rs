//! Keeps the zygote alive.
//!
//! The zygote is a separate process precisely because it must stay
//! single-threaded to fork safely, which means the master cannot simply
//! restart it in-process — it has to supervise it the way any process manager
//! would.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Child;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long a zygote may take to boot the application and bind its socket.
const READY_TIMEOUT: Duration = Duration::from_secs(120);
/// How often the supervisor checks whether the zygote is still alive.
const POLL_INTERVAL: Duration = Duration::from_millis(200);
/// How long to wait after a failed restart before trying again.
const RESTART_BACKOFF: Duration = Duration::from_secs(1);

/// Spawns the zygote and restarts it if it dies.
#[derive(Debug)]
pub struct Supervisor {
    executable: PathBuf,
    args: Vec<OsString>,
    socket: PathBuf,
    /// Environment for the zygote, so a pool can be told which area it serves.
    env: Vec<(String, String)>,
    /// Times this zygote has been restarted. Reported as a metric: any value
    /// above zero means the application crashed, which an operator wants to
    /// know without reading logs.
    restarts: Arc<AtomicU64>,
    child: Mutex<Option<Child>>,
    /// Process-group id of the running zygote, which is its own pid.
    ///
    /// Kept separately because it is still needed after the zygote has been
    /// reaped, to clean up the children it forked.
    group: Mutex<Option<u32>>,
    stopping: AtomicBool,
}

impl Supervisor {
    /// Describes a zygote without starting it.
    pub fn with_env(
        executable: PathBuf,
        args: Vec<OsString>,
        socket: PathBuf,
        env: Vec<(String, String)>,
    ) -> Self {
        Self {
            executable,
            args,
            socket,
            env,
            restarts: Arc::new(AtomicU64::new(0)),
            child: Mutex::new(None),
            group: Mutex::new(None),
            stopping: AtomicBool::new(false),
        }
    }

    /// How many times this zygote has been restarted.
    pub fn restarts(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.restarts)
    }

    /// Wait for the zygote to bind. Serving children report readiness separately.
    ///
    /// Fails if the zygote exits before binding its socket — a broken boot
    /// script, for instance. The caller should treat that as fatal rather than
    /// serve traffic from a zygote that never booted.
    pub fn start(&self) -> Result<(), String> {
        let _ = std::fs::remove_file(&self.socket);
        self.spawn()?;
        self.wait_until_bound()
    }

    fn spawn(&self) -> Result<(), String> {
        // Spawned as its own process-group leader, and with a parent-death
        // signal, so neither a restart nor a killed master can leak the tree.
        let child = phrust_zygote::spawn_zygote(&self.executable, &self.args, &self.env)
            .map_err(|error| format!("cannot spawn zygote: {error}"))?;
        *self.group.lock().expect("supervisor mutex") = Some(child.id());
        *self.child.lock().expect("supervisor mutex") = Some(child);
        Ok(())
    }

    fn wait_until_bound(&self) -> Result<(), String> {
        let deadline = Instant::now() + READY_TIMEOUT;
        while Instant::now() < deadline {
            if self.socket.exists() {
                return Ok(());
            }
            if let Some(status) = self.exited() {
                return Err(format!("zygote exited before becoming ready: {status}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(format!(
            "zygote did not bind {} within {READY_TIMEOUT:?}",
            self.socket.display()
        ))
    }

    /// Returns the exit status if the zygote has died, reaping it.
    fn exited(&self) -> Option<std::process::ExitStatus> {
        let mut guard = self.child.lock().expect("supervisor mutex");
        match guard.as_mut() {
            Some(child) => child.try_wait().ok().flatten(),
            None => None,
        }
    }

    /// Watches the zygote and restarts it when it dies. Never returns until
    /// [`Supervisor::stop`] is called.
    pub fn supervise(&self, pool: &phrust_master::Pool) {
        let mut last_live = Instant::now();
        while !self.stopping.load(Ordering::Relaxed) {
            std::thread::sleep(POLL_INTERVAL);
            if self.stopping.load(Ordering::Relaxed) {
                return;
            }
            if pool.live() > 0 {
                last_live = Instant::now();
            } else if last_live.elapsed() >= READY_TIMEOUT {
                tracing::error!("no child reached the request loop within the startup deadline");
                self.stop();
                std::process::exit(phrust_zygote::EXIT_REFUSED);
            }
            let Some(status) = self.exited() else {
                continue;
            };

            if status.code() == Some(phrust_zygote::EXIT_REFUSED) {
                // The zygote refused to start, and it will refuse again for the
                // same reason. Restarting would spin, printing the same message
                // forever while the server answered 502 to everything — which
                // is how a configuration mistake becomes an outage that looks
                // like a crash loop.
                tracing::error!(
                    "zygote refused to start; not restarting. The reason is \
                     above this line."
                );
                self.stop();
                std::process::exit(phrust_zygote::EXIT_REFUSED);
            }

            self.restarts.fetch_add(1, Ordering::Relaxed);
            tracing::error!(%status, "zygote died; restarting");
            // Its children outlived it. They can never serve another request -
            // the new zygote binds a new socket - so they would sit there
            // holding memory indefinitely.
            self.terminate_group();
            // The dead zygote's socket file is stale; the new one rebinds it.
            let _ = std::fs::remove_file(&self.socket);

            match self.spawn().and_then(|()| self.wait_until_bound()) {
                Ok(()) => tracing::info!("zygote restarted"),
                Err(error) => {
                    tracing::error!(%error, "zygote restart failed; retrying");
                    std::thread::sleep(RESTART_BACKOFF);
                }
            }
        }
    }

    /// Kills the current zygote's process group, children included.
    fn terminate_group(&self) {
        if let Some(group) = self.group.lock().expect("supervisor mutex").take() {
            phrust_zygote::terminate_process_group(group);
        }
    }

    /// Stops supervising and kills the zygote and all its children.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        self.terminate_group();
        if let Some(mut child) = self.child.lock().expect("supervisor mutex").take() {
            let _ = child.kill();
            // Reap it: a killed child that is never waited on becomes a zombie.
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_file(self.socket.with_extension("live"));
    }
}
