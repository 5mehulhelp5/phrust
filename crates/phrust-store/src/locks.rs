//! A lease lives from session read to close, even across lazy writes. The
//! filesystem variant bounds inode usage with a fixed set of lock stripes.
use super::{Error, Result};
use std::collections::HashSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Local {
    held: Mutex<HashSet<Vec<u8>>>,
    changed: Condvar,
}

pub(super) struct Locks {
    local: Arc<Local>,
    path: Option<PathBuf>,
}

pub struct Lease {
    key: Vec<u8>,
    local: Option<Arc<Local>>,
    _file: Option<File>,
}

impl Lease {
    pub fn key(&self) -> &[u8] {
        &self.key
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(local) = &self.local {
            local
                .held
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.key);
            local.changed.notify_all();
        }
        // Closing the file also releases the kernel lock on process exit.
    }
}

impl Locks {
    pub fn new(root: Option<&Path>) -> Result<Self> {
        let path = root.map(|p| p.join("locks"));
        if let Some(dir) = &path {
            super::disk::directory(dir)?;
        }
        Ok(Self {
            path,
            local: Arc::default(),
        })
    }

    pub fn acquire(&self, key: &[u8], timeout: Duration) -> Result<Lease> {
        if let Some(dir) = &self.path {
            // Stable FNV-1a, independent of process or Rust version.
            let hash = key.iter().fold(2166136261u32, |h, b| {
                (h ^ u32::from(*b)).wrapping_mul(16777619)
            });
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .mode(0o600)
                .write(true)
                .open(dir.join(format!("{:03x}", hash % 4096)))?;
            let start = Instant::now();
            loop {
                match file.try_lock() {
                    Ok(()) => {
                        return Ok(Lease {
                            key: key.to_vec(),
                            local: None,
                            _file: Some(file),
                        });
                    }
                    Err(TryLockError::Error(e)) => return Err(e.into()),
                    Err(TryLockError::WouldBlock) if start.elapsed() >= timeout => {
                        return Err(Error::Timeout);
                    }
                    Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
                }
            }
        }
        let held = self.local.held.lock().map_err(|_| Error::Corrupt)?;
        let (mut held, _) = self
            .local
            .changed
            .wait_timeout_while(held, timeout, |ids| ids.contains(key))
            .map_err(|_| Error::Corrupt)?;
        if !held.insert(key.to_vec()) {
            return Err(Error::Timeout);
        }
        Ok(Lease {
            key: key.to_vec(),
            local: Some(self.local.clone()),
            _file: None,
        })
    }
}
