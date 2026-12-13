//! Two named databases in one LMDB transaction per table. Keys in the
//! deadline index sort by big-endian timestamp, so cleanup never scans live
//! values or depends on PHP's probabilistic GC running.
use super::{Error, Record, Result, now};
use lmdb::{
    Cursor, Database, DatabaseFlags, Environment, EnvironmentFlags, RwTransaction, Transaction,
    WriteFlags,
};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

struct Pending {
    key: Vec<u8>,
    bytes: Vec<u8>,
    ttl: i64,
    done: mpsc::Sender<Result<()>>,
}

pub(super) fn directory(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    Ok(())
}

pub(super) struct Disk {
    env: Environment,
    records: Database,
    deadlines: Database,
    pending: Mutex<Vec<Pending>>,
    writer: Mutex<()>,
    pub grouped: AtomicU64,
    data_file: std::path::PathBuf,
}

fn timestamp(value: &[u8]) -> Result<u64> {
    Ok(u64::from_be_bytes(
        value.first_chunk().copied().ok_or(Error::Corrupt)?,
    ))
}

fn encoded(time: u64, bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(8 + bytes.len());
    result.extend_from_slice(&time.to_be_bytes());
    result.extend_from_slice(bytes);
    result
}

impl Disk {
    pub fn open(path: &Path, limit: usize) -> Result<Self> {
        directory(path)?;
        let env = Environment::new()
            .set_max_dbs(2)
            .set_max_readers(1024)
            .set_flags(EnvironmentFlags::NO_TLS)
            .set_map_size(limit)
            .open_with_permissions(path, 0o600)?;
        let records = env.create_db(Some("data-v1"), DatabaseFlags::empty())?;
        let deadlines = env.create_db(Some("expiry-v1"), DatabaseFlags::empty())?;
        Ok(Self {
            env,
            records,
            deadlines,
            pending: Mutex::default(),
            writer: Mutex::default(),
            grouped: AtomicU64::default(),
            data_file: path.join("data.mdb"),
        })
    }

    pub fn file_size(&self) -> Option<u64> {
        std::fs::metadata(&self.data_file).ok().map(|m| m.len())
    }

    fn lookup(&self, tx: &impl Transaction, key: &[u8]) -> Result<Option<Record>> {
        match tx.get(self.records, &key) {
            Ok(raw) => Ok(Some(Record {
                expires: timestamp(raw)?,
                bytes: raw[8..].into(),
            })),
            Err(lmdb::Error::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn get(&self, key: &[u8]) -> Result<Option<Arc<[u8]>>> {
        let tx = self.env.begin_ro_txn()?;
        Ok(self
            .lookup(&tx, key)?
            .filter(|r| r.expires > now())
            .map(|r| r.bytes))
    }

    fn expire(&self, tx: &mut RwTransaction<'_>, time: u64, limit: usize) -> Result<usize> {
        let mut keys = Vec::new();
        {
            let mut cursor = tx.open_ro_cursor(self.deadlines)?;
            for (key, _) in cursor.iter().take(limit) {
                if timestamp(key)? > time {
                    break;
                }
                keys.push(key.to_vec());
            }
        }
        for item in &keys {
            tx.del(self.deadlines, item, None)?;
            tx.del(self.records, &&item[8..], None)?;
        }
        Ok(keys.len())
    }

    // A caller draining the queue owns the synchronous commit. Other threads
    // can enqueue during fsync. No timer, background writer, or early ACK.
    // The writer mutex is never acquired while holding the pending mutex.
    pub fn set(&self, key: &[u8], bytes: &[u8], ttl: i64) -> Result<()> {
        super::expiry(now(), ttl)?;
        let (done, receipt) = mpsc::channel();
        self.pending
            .lock()
            .map_err(|_| Error::Corrupt)?
            .push(Pending {
                key: key.to_vec(),
                bytes: bytes.to_vec(),
                ttl,
                done,
            });
        let _writer = self.writer.lock().map_err(|_| Error::Corrupt)?;
        if let Ok(result) = receipt.try_recv() {
            return result;
        }
        let batch = std::mem::take(&mut *self.pending.lock().map_err(|_| Error::Corrupt)?);
        if batch.len() == 1 {
            return self.commit(&batch);
        }
        match self.commit(&batch) {
            Ok(()) => {
                self.grouped
                    .fetch_add(batch.len() as u64, Ordering::Relaxed);
                for item in batch {
                    let _ = item.done.send(Ok(()));
                }
            }
            Err(Error::Lmdb(lmdb::Error::MapFull | lmdb::Error::TxnFull)) => {
                // The batch aborted. Let small writes that still fit succeed.
                for item in batch {
                    let result = self.commit(std::slice::from_ref(&item));
                    let _ = item.done.send(result);
                }
            }
            Err(e) => {
                for item in batch {
                    let result = match &e {
                        Error::Lmdb(code) => Error::Lmdb(*code),
                        Error::Ttl => Error::Ttl,
                        _ => Error::Corrupt,
                    };
                    let _ = item.done.send(Err(result));
                }
            }
        }
        receipt.try_recv().map_err(|_| Error::Corrupt)?
    }

    fn commit(&self, writes: &[Pending]) -> Result<()> {
        let mut tx = self.env.begin_rw_txn()?;
        let time = now();
        self.expire(&mut tx, time, 32 * writes.len())?;
        for write in writes {
            let key = &write.key;
            let expires = super::expiry(time, write.ttl)?;
            let previous = match tx.get(self.records, key) {
                Ok(data) => timestamp(data)?,
                Err(lmdb::Error::NotFound) => u64::MAX,
                Err(e) => return Err(e.into()),
            };
            if previous != expires {
                if previous != u64::MAX {
                    tx.del(self.deadlines, &encoded(previous, key), None)?;
                }
                if expires != u64::MAX {
                    tx.put(
                        self.deadlines,
                        &encoded(expires, key),
                        &[],
                        WriteFlags::empty(),
                    )?;
                }
            }
            let raw = tx.reserve(
                self.records,
                key,
                8 + write.bytes.len(),
                WriteFlags::empty(),
            )?;
            raw[..8].copy_from_slice(&expires.to_be_bytes());
            raw[8..].copy_from_slice(&write.bytes);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn change<T>(
        &self,
        key: &[u8],
        f: impl FnOnce(Option<&Record>, u64) -> Result<(Option<Record>, T)>,
    ) -> Result<T> {
        let mut tx = self.env.begin_rw_txn()?;
        let time = now();
        self.expire(&mut tx, time, 32)?;
        let old = self.lookup(&tx, key)?;
        let (next, result) = f(old.as_ref().filter(|r| r.expires > time), time)?;
        if let Some(record) = &old
            && record.expires != u64::MAX
        {
            tx.del(self.deadlines, &encoded(record.expires, key), None)?;
        }
        if let Some(record) = next {
            tx.put(
                self.records,
                &key,
                &encoded(record.expires, &record.bytes),
                WriteFlags::empty(),
            )?;
            if record.expires != u64::MAX {
                tx.put(
                    self.deadlines,
                    &encoded(record.expires, key),
                    &[],
                    WriteFlags::empty(),
                )?;
            }
        } else if old.is_some() {
            tx.del(self.records, &key, None)?;
        }
        tx.commit()?;
        Ok(result)
    }

    pub fn gc(&self) -> Result<usize> {
        let mut tx = self.env.begin_rw_txn()?;
        let n = self.expire(&mut tx, now(), 256)?;
        tx.commit()?;
        Ok(n)
    }

    pub fn clear(&self) -> Result<()> {
        let mut tx = self.env.begin_rw_txn()?;
        tx.clear_db(self.deadlines)?;
        tx.clear_db(self.records)?;
        tx.commit()?;
        Ok(())
    }
}
