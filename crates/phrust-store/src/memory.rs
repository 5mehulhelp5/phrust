use super::{Error, Record, Result, now};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Memory(Mutex<Entries>);

#[derive(Default)]
struct Entries {
    values: HashMap<Arc<[u8]>, Record>,
    deadlines: BTreeSet<(u64, Arc<[u8]>)>,
    used: usize,
    evicted: u64,
}

// Charge metadata too so millions of empty strings cannot bypass the budget.
// The allocator and spare HashMap capacity are outside this accounting.
fn cost(key: &[u8], record: &Record) -> usize {
    192 + key.len() + record.bytes.len()
}

impl Entries {
    fn remove(&mut self, key: &[u8]) {
        if let Some((id, old)) = self.values.remove_entry(key) {
            self.used -= cost(key, &old);
            self.deadlines.remove(&(old.expires, id));
        }
    }

    fn expire(&mut self, time: u64, limit: usize) -> usize {
        let start = self.values.len();
        while start - self.values.len() < limit {
            let Some((expires, id)) = self.deadlines.first() else {
                break;
            };
            if *expires > time {
                break;
            }
            self.remove(&id.clone());
        }
        start - self.values.len()
    }
}

impl Memory {
    pub fn usage(&self) -> Option<(usize, usize, u64)> {
        let map = self.0.lock().ok()?;
        Some((map.used, map.values.len(), map.evicted))
    }

    pub fn get(&self, key: &[u8]) -> Result<Option<Arc<[u8]>>> {
        let mut map = self.0.lock().map_err(|_| Error::Corrupt)?;
        match map.values.get(key) {
            Some(record) if record.expires > now() => Ok(Some(record.bytes.clone())),
            Some(_) => {
                map.remove(key);
                Ok(None)
            }
            None => Ok(None),
        }
    }

    pub fn change<T>(
        &self,
        key: &[u8],
        limit: usize,
        evict: bool,
        f: impl FnOnce(Option<&Record>, u64) -> Result<(Option<Record>, T)>,
    ) -> Result<T> {
        let mut map = self.0.lock().map_err(|_| Error::Corrupt)?;
        let time = now();
        map.expire(time, 32);
        let old = map.values.get(key);
        let (record, result) = f(old.filter(|r| r.expires > time), time)?;
        let old_size = old.map_or(0, |v| cost(key, v));
        let size = record.as_ref().map_or(0, |v| cost(key, v));
        let required = (map.used - old_size + size).saturating_sub(limit);
        if required > 0 {
            if !evict || size > limit {
                return Err(Error::Full);
            }
            // Bound lock hold time. Do not lose other values on a failed set.
            let mut freed = 0;
            let mut victims = Vec::new();
            for (_, id) in map.deadlines.iter().take(256) {
                if id.as_ref() == key {
                    continue;
                }
                freed += cost(id, &map.values[id]);
                victims.push(id.clone());
                if freed >= required {
                    break;
                }
            }
            if freed < required {
                return Err(Error::Full);
            }
            for id in victims {
                map.remove(&id);
                map.evicted += 1;
            }
        }
        map.remove(key);
        if let Some(record) = record {
            let id: Arc<[u8]> = key.into();
            map.used += size;
            if record.expires != u64::MAX {
                map.deadlines.insert((record.expires, id.clone()));
            }
            map.values.insert(id, record);
        }
        Ok(result)
    }

    pub fn gc(&self) -> Result<usize> {
        Ok(self
            .0
            .lock()
            .map_err(|_| Error::Corrupt)?
            .expire(now(), 256))
    }

    pub fn clear(&self) -> Result<()> {
        let mut map = self.0.lock().map_err(|_| Error::Corrupt)?;
        *map = Entries {
            evicted: map.evicted,
            ..Entries::default()
        };
        Ok(())
    }
}
