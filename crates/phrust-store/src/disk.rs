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
    map_size: usize,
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
            map_size: limit,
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
        self.with_cleanup(32 * writes.len(), |tx, time, guard| {
            self.write_batch(tx, time, writes)?;
            if guard {
                self.keep_headroom(tx, writes.iter().map(|w| w.bytes.len()).sum())?;
            }
            Ok(())
        })
    }

    // At high water, check that LMDB can still allocate working pages for
    // copy-on-write cleanup. A 481-byte key is outside the public namespace.
    // Create and delete it in the same transaction, so it is never visible.
    // A failed allocation aborts the pending write and preserves live rows.
    fn keep_headroom(&self, tx: &mut RwTransaction<'_>, bytes: usize) -> Result<()> {
        const GUARD: [u8; 481] = [0; 481];
        static PAGES: [u8; 64 * 1024] = [0; 64 * 1024];
        let threshold = self.map_size.saturating_sub(2 * PAGES.len() + bytes);
        if self.file_size().is_some_and(|size| size < threshold as u64) {
            return Ok(());
        }
        tx.put(self.records, &GUARD, &PAGES, WriteFlags::NO_OVERWRITE)?;
        tx.del(self.records, &GUARD, None)?;
        Ok(())
    }

    // At capacity even deleting rows needs copy-on-write pages. If the
    // combined transaction cannot fit, commit a smaller cleanup separately
    // and retry just the mutation against the new snapshot.
    fn with_cleanup<T>(
        &self,
        limit: usize,
        write: impl Fn(&mut RwTransaction<'_>, u64, bool) -> Result<T>,
    ) -> Result<T> {
        let attempt = |clean: bool| {
            let mut tx = self.env.begin_rw_txn()?;
            let time = now();
            // Let cleanup use the headroom. Deleted pages may be available
            // only after the current transaction and older readers finish.
            let guard = clean && self.expire(&mut tx, time, limit)? == 0;
            let result = write(&mut tx, time, guard)?;
            tx.commit()?;
            Ok(result)
        };
        match attempt(true) {
            Err(Error::Lmdb(lmdb::Error::MapFull)) if self.cleanup(limit)? > 0 => attempt(false),
            result => result,
        }
    }

    fn write_batch(&self, tx: &mut RwTransaction<'_>, time: u64, writes: &[Pending]) -> Result<()> {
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
        Ok(())
    }

    pub fn change<T>(
        &self,
        key: &[u8],
        f: impl Fn(Option<&Record>, u64) -> Result<(Option<Record>, T)>,
    ) -> Result<T> {
        self.with_cleanup(32, |tx, time, guard| {
            let old = self.lookup(tx, key)?;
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
                if guard {
                    self.keep_headroom(tx, record.bytes.len())?;
                }
            } else if old.is_some() {
                tx.del(self.records, &key, None)?;
            }
            Ok(result)
        })
    }

    pub fn gc(&self) -> Result<usize> {
        self.cleanup(256)
    }

    fn cleanup(&self, mut limit: usize) -> Result<usize> {
        loop {
            let attempt = || {
                let mut tx = self.env.begin_rw_txn()?;
                let count = self.expire(&mut tx, now(), limit)?;
                tx.commit()?;
                Ok(count)
            };
            match attempt() {
                Err(Error::Lmdb(lmdb::Error::MapFull)) if limit > 1 => limit /= 2,
                result => return result,
            }
        }
    }

    pub fn clear(&self) -> Result<()> {
        let mut tx = self.env.begin_rw_txn()?;
        tx.clear_db(self.deadlines)?;
        tx.clear_db(self.records)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill_with_expired_rows(path: &Path) -> Disk {
        let disk = Disk::open(path, 1 << 20).unwrap();
        disk.set(b"live", b"keep", 0).unwrap();
        // Simulate records that expired together after filling the map.
        // Backdate the timestamps directly so the test needs no sleeps.
        for i in 1u64.. {
            let key = format!("foo{i}");
            let insert = || -> Result<()> {
                let mut tx = disk.env.begin_rw_txn()?;
                tx.put(
                    disk.deadlines,
                    &encoded(i, key.as_bytes()),
                    &[],
                    WriteFlags::empty(),
                )?;
                tx.put(
                    disk.records,
                    &key,
                    &encoded(i, &[0; 500]),
                    WriteFlags::empty(),
                )?;
                tx.commit()?;
                Ok(())
            };
            if let Err(e) = insert() {
                assert!(matches!(e, Error::Lmdb(lmdb::Error::MapFull)), "{e}");
                break;
            }
        }
        disk
    }

    #[test]
    fn expired_full_map_recovers_without_clearing_live_rows() {
        let dir = tempfile::tempdir().unwrap();
        let disk = fill_with_expired_rows(dir.path());
        disk.set(b"new", b"ok", 60).unwrap();
        drop(disk);
        let disk = Disk::open(dir.path(), 1 << 20).unwrap();
        assert_eq!(&*disk.get(b"new").unwrap().unwrap(), b"ok");
        assert_eq!(&*disk.get(b"live").unwrap().unwrap(), b"keep");
    }

    #[test]
    fn full_map_retries_an_increment_once_without_changing_live_rows() {
        let dir = tempfile::tempdir().unwrap();
        let disk = fill_with_expired_rows(dir.path());
        let cache = crate::Table {
            data: crate::Data::Disk(disk),
            limit: 1 << 20,
            evict: false,
            rejected: AtomicU64::default(),
        };
        assert_eq!(cache.increment(b"counter", 1, 0).unwrap(), 1);
        assert_eq!(&*cache.get(b"counter").unwrap().unwrap(), b"1");
        assert_eq!(&*cache.get(b"live").unwrap().unwrap(), b"keep");
    }

    #[test]
    fn gc_can_make_progress_at_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let disk = fill_with_expired_rows(dir.path());
        assert!(disk.gc().unwrap() > 0);
        assert_eq!(&*disk.get(b"live").unwrap().unwrap(), b"keep");
    }
}
