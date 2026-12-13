//! Bounded binary tables shared by Phrust workers. No PHP or Zend pointers
//! cross into this crate. Each operation owns its transaction or mutex.
#![forbid(unsafe_code)]

mod disk;
mod locks;
mod memory;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use locks::Lease;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("configure [store] before using shared data")]
    Disabled,
    #[error("shared data cannot be accessed before the zygote forks")]
    BeforeFork,
    #[error("store keys must contain 1 to 480 bytes")]
    Key,
    #[error("invalid TTL")]
    Ttl,
    #[error("store capacity exceeded")]
    Full,
    #[error("invalid or overflowing integer")]
    Counter,
    #[error("session lock timed out")]
    Timeout,
    #[error("invalid store configuration: {0}")]
    Config(&'static str),
    #[error("invalid store data")]
    Corrupt,
    #[error("store I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("LMDB: {0}")]
    Lmdb(#[from] lmdb::Error),
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Memory,
    Lmdb,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Eviction {
    #[default]
    Reject,
    EarliestExpiry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub backend: Backend,
    pub path: Option<PathBuf>,
    #[serde(default = "default_mib")]
    pub cache_mib: usize,
    #[serde(default)]
    pub cache_eviction: Eviction,
    #[serde(default = "default_mib")]
    pub session_mib: usize,
    #[serde(default = "default_timeout")]
    pub lock_timeout_ms: u64,
}

fn default_mib() -> usize {
    64
}
fn default_timeout() -> u64 {
    2000
}

impl Config {
    pub fn validate(&self, in_process: bool) -> Result<()> {
        if self.backend == Backend::Lmdb && self.cache_eviction != Eviction::Reject {
            return Err(Error::Config("cache_eviction requires the memory backend"));
        }
        match self.backend {
            Backend::Memory if !in_process => {
                return Err(Error::Config(
                    "memory requires pool.in_process = true. Use lmdb for process workers",
                ));
            }
            Backend::Memory if self.path.is_some() => {
                return Err(Error::Config("memory takes no path"));
            }
            Backend::Lmdb if !self.path.as_ref().is_some_and(|p| p.is_absolute()) => {
                return Err(Error::Config("lmdb requires an absolute path"));
            }
            _ => {}
        }
        for size in [self.cache_mib, self.session_mib] {
            if size == 0 || size > (isize::MAX as usize >> 20) {
                return Err(Error::Config(
                    "cache_mib and session_mib must be positive and fit the address space",
                ));
            }
        }
        if !(1..=60000).contains(&self.lock_timeout_ms) {
            return Err(Error::Config("lock_timeout_ms must be between 1 and 60000"));
        }
        Ok(())
    }
}

pub struct Store {
    pub cache: Table,
    pub sessions: Table,
    locks: locks::Locks,
    timeout: Duration,
}

impl Store {
    pub fn open(config: &Config) -> Result<Self> {
        config.validate(true)?;
        let table = |name: &str, mib| -> Result<Table> {
            let limit = mib << 20;
            let data = match &config.path {
                None => Data::Memory(memory::Memory::default()),
                Some(root) => Data::Disk(disk::Disk::open(&root.join(name), limit)?),
            };
            Ok(Table {
                data,
                limit,
                evict: name == "cache" && config.cache_eviction == Eviction::EarliestExpiry,
                rejected: AtomicU64::default(),
            })
        };
        Ok(Self {
            cache: table("cache", config.cache_mib)?,
            sessions: table("sessions", config.session_mib)?,
            locks: locks::Locks::new(config.path.as_deref())?,
            timeout: Duration::from_millis(config.lock_timeout_ms),
        })
    }

    /// Hold only a per-ID lease across the PHP read/modify/write sequence.
    pub fn lock(&self, key: &[u8]) -> Result<Lease> {
        check_key(key)?;
        self.locks.acquire(key, self.timeout)
    }
}

struct Runtime {
    config: Config,
    parent: Option<u32>,
    store: OnceLock<Result<Store>>,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// Never inherit LMDB handles across fork. The master verifies the directory
/// separately, and each child opens its own environments on first use.
pub fn install(config: Config, in_process: bool) -> Result<()> {
    config.validate(in_process)?;
    let runtime = Runtime {
        config,
        parent: (!in_process).then(std::process::id),
        store: OnceLock::new(),
    };
    if in_process {
        let store = Store::open(&runtime.config)?;
        let _ = runtime.store.set(Ok(store));
    }
    RUNTIME
        .set(runtime)
        .map_err(|_| Error::Config("store already installed"))
}

/// Also true during zygote startup, when data access is still deferred.
pub fn configured() -> bool {
    RUNTIME.get().is_some()
}

pub fn current() -> Result<&'static Store> {
    let rt = RUNTIME.get().ok_or(Error::Disabled)?;
    if rt.parent == Some(std::process::id()) {
        return Err(Error::BeforeFork);
    }
    rt.store
        .get_or_init(|| Store::open(&rt.config))
        .as_ref()
        .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))
}

/// Snapshot without opening any additional LMDB environment. In a process
/// pool only file lengths and configured limits are visible to the master.
pub struct Usage {
    pub name: &'static str,
    pub limit: usize,
    pub memory: Option<(usize, usize, u64)>,
    pub file_bytes: Option<u64>,
    pub grouped: Option<u64>,
    pub rejected: Option<u64>,
}

pub fn usage() -> Option<[Usage; 2]> {
    let rt = RUNTIME.get()?;
    let store = rt.store.get().and_then(|store| store.as_ref().ok());
    let snapshot = |name, mib, table: Option<&Table>| {
        let mut data = Usage {
            name,
            limit: mib << 20,
            memory: None,
            file_bytes: None,
            grouped: None,
            rejected: table.map(|t| t.rejected.load(Relaxed)),
        };
        match table.map(|t| &t.data) {
            Some(Data::Memory(m)) => data.memory = m.usage(),
            Some(Data::Disk(d)) => {
                data.grouped = Some(d.grouped.load(Relaxed));
                data.file_bytes = d.file_size();
            }
            None => {
                data.file_bytes = rt
                    .config
                    .path
                    .as_ref()
                    .and_then(|p| p.join(name).join("data.mdb").metadata().ok())
                    .map(|m| m.len());
            }
        }
        data
    };
    Some([
        snapshot("cache", rt.config.cache_mib, store.map(|s| &s.cache)),
        snapshot(
            "sessions",
            rt.config.session_mib,
            store.map(|s| &s.sessions),
        ),
    ])
}

pub struct Table {
    data: Data,
    limit: usize,
    evict: bool,
    rejected: AtomicU64,
}

enum Data {
    Memory(memory::Memory),
    Disk(disk::Disk),
}

#[derive(Clone)]
struct Record {
    expires: u64,
    bytes: Arc<[u8]>,
}

fn check_key(key: &[u8]) -> Result<()> {
    if (1..=480).contains(&key.len()) {
        Ok(())
    } else {
        Err(Error::Key)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn expiry(time: u64, ttl: i64) -> Result<u64> {
    if ttl == 0 {
        return Ok(u64::MAX);
    }
    let ms = u64::try_from(ttl)
        .ok()
        .and_then(|v| v.checked_mul(1000))
        .ok_or(Error::Ttl)?;
    time.checked_add(ms).ok_or(Error::Ttl)
}

impl Table {
    pub fn get(&self, key: &[u8]) -> Result<Option<Arc<[u8]>>> {
        check_key(key)?;
        match &self.data {
            Data::Memory(m) => m.get(key),
            Data::Disk(d) => d.get(key),
        }
    }

    fn change<T>(
        &self,
        key: &[u8],
        f: impl FnOnce(Option<&Record>, u64) -> Result<(Option<Record>, T)>,
    ) -> Result<T> {
        check_key(key)?;
        match &self.data {
            Data::Memory(m) => m.change(key, self.limit, self.evict, f),
            Data::Disk(d) => d.change(key, f),
        }
    }

    /// TTL in seconds. Zero keeps a cache entry until explicitly removed.
    pub fn set(&self, key: &[u8], bytes: &[u8], ttl: i64) -> Result<()> {
        self.write(key, bytes, ttl).inspect_err(|error| {
            if matches!(error, Error::Full | Error::Lmdb(lmdb::Error::MapFull)) {
                self.rejected.fetch_add(1, Relaxed);
            }
        })
    }

    fn write(&self, key: &[u8], bytes: &[u8], ttl: i64) -> Result<()> {
        if bytes.len() > self.limit {
            return Err(Error::Full);
        }
        if let Data::Disk(disk) = &self.data {
            check_key(key)?;
            return disk.set(key, bytes, ttl);
        }
        self.change(key, |_, time| {
            Ok((
                Some(Record {
                    expires: expiry(time, ttl)?,
                    bytes: bytes.into(),
                }),
                (),
            ))
        })
    }

    /// Update the deadline under the same lock as increment. A concurrent
    /// value change must never be overwritten by a stale read in userland.
    pub fn touch(&self, key: &[u8], ttl: i64) -> Result<bool> {
        self.change(key, |old, time| {
            let Some(mut item) = old.cloned() else {
                return Ok((None, false));
            };
            item.expires = expiry(time, ttl)?;
            Ok((Some(item), true))
        })
    }

    pub fn delete(&self, key: &[u8]) -> Result<bool> {
        self.change(key, |old, _| Ok((None, old.is_some())))
    }

    /// Update and read in the same critical section. An existing counter
    /// keeps its original deadline, even when incremented very frequently.
    pub fn increment(&self, key: &[u8], delta: i64, ttl: i64) -> Result<i64> {
        self.change(key, |old, time| {
            let mut expires = expiry(time, ttl)?;
            let previous: i64 = match old {
                None => 0,
                Some(v) => {
                    expires = v.expires;
                    std::str::from_utf8(&v.bytes)
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .ok_or(Error::Counter)?
                }
            };
            let n = previous.checked_add(delta).ok_or(Error::Counter)?;
            Ok((
                Some(Record {
                    expires,
                    bytes: n.to_string().as_bytes().into(),
                }),
                n,
            ))
        })
    }

    pub fn clear(&self) -> Result<()> {
        match &self.data {
            Data::Memory(m) => m.clear(),
            Data::Disk(d) => d.clear(),
        }
    }

    pub fn gc(&self) -> Result<usize> {
        match &self.data {
            Data::Memory(m) => m.gc(),
            Data::Disk(d) => d.gc(),
        }
    }
}
