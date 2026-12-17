use phrust_store::{Backend, Config, Error, Store};
use std::time::Duration;

fn config(backend: Backend, dir: &tempfile::TempDir) -> Config {
    Config {
        backend,
        path: (backend == Backend::Lmdb).then(|| dir.path().to_owned()),
        cache_mib: 1,
        cache_eviction: Default::default(),
        session_mib: 1,
        lock_timeout_ms: 10,
    }
}

#[test]
fn rejects_split_memory_pools_and_ambiguous_paths() {
    let dir = tempfile::tempdir().unwrap();
    let mut memory = config(Backend::Memory, &dir);
    assert!(memory.validate(false).is_err());
    memory.path = Some(dir.path().into());
    assert!(memory.validate(true).is_err());
    memory.backend = Backend::Lmdb;
    assert!(memory.validate(false).is_ok());
    memory.path = Some("relative".into());
    assert!(memory.validate(true).is_err());
}

#[test]
fn add_only_replaces_expired_entries_and_preserves_a_winners_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let stores = [Backend::Memory, Backend::Lmdb].map(|b| Store::open(&config(b, &dir)).unwrap());
    for store in &stores {
        let c = &store.cache;
        assert!(matches!(c.add(b"", b"value", 1), Err(Error::Key)));
        assert!(matches!(c.add(b"k", b"value", -1), Err(Error::Ttl)));
        assert!(matches!(
            c.add(b"k", &vec![0; 1048577], 1),
            Err(Error::Full)
        ));
        assert!(c.add(b"k", b"first", 1).unwrap());
        assert!(!c.add(b"k", b"second", 0).unwrap());
        assert_eq!(&*c.get(b"k").unwrap().unwrap(), b"first");
        assert!(c.add(b"keep", b"", 0).unwrap());
        assert!(!c.add(b"keep", b"x", 1).unwrap());
    }
    std::thread::sleep(Duration::from_millis(1050));
    for store in &stores {
        let c = &store.cache;
        assert!(c.add(b"k", b"after", 0).unwrap());
        assert_eq!(&*c.get(b"k").unwrap().unwrap(), b"after");
        assert!(!c.add(b"keep", b"still here", 1).unwrap());
        assert!(c.get(b"keep").unwrap().unwrap().is_empty());
    }
}

#[test]
fn binary_values_expiry_and_independent_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let stores = [Backend::Memory, Backend::Lmdb].map(|b| Store::open(&config(b, &dir)).unwrap());
    for store in &stores {
        let c = &store.cache;
        assert!(matches!(c.set(b"", b"value", 1), Err(Error::Key)));
        assert!(matches!(c.set(&[0; 481], b"", 0), Err(Error::Key)));
        assert!(matches!(c.set(b"k", b"", -1), Err(Error::Ttl)));
        assert!(matches!(c.set(b"k", b"", i64::MAX), Err(Error::Ttl)));
        c.set(b"k\0", b"v\0", 0).unwrap();
        assert_eq!(&*c.get(b"k\0").unwrap().unwrap(), b"v\0");
        assert!(matches!(c.increment(b"k\0", 1, 0), Err(Error::Counter)));
        assert!(matches!(
            c.set(b"k\0", &vec![1; 1048577], 0),
            Err(Error::Full)
        ));
        assert_eq!(&*c.get(b"k\0").unwrap().unwrap(), b"v\0");
        assert!(!c.touch(b"absent", 1).unwrap());
        c.set(b"expiring", b"gone", 0).unwrap();
        assert!(c.touch(b"expiring", 1).unwrap());
        c.set(b"rewrite", b"old", 1).unwrap();
        c.set(b"rewrite", b"new", 0).unwrap();
        c.set(b"empty", b"", 0).unwrap();
        assert!(c.get(b"empty").unwrap().is_some());
        assert_eq!(c.increment(b"counter", 2, 1).unwrap(), 2);
        assert_eq!(c.increment(b"counter", -5, 0).unwrap(), -3);
        assert_eq!(c.increment(b"overflow", i64::MAX, 0).unwrap(), i64::MAX);
        assert!(matches!(
            c.increment(b"overflow", 1, 0),
            Err(Error::Counter)
        ));
        store.sessions.set(b"rewrite", b"session", 60).unwrap();
    }
    std::thread::sleep(Duration::from_millis(1050));
    for store in &stores {
        let c = &store.cache;
        assert_eq!(c.gc().unwrap(), 2);
        assert!(c.get(b"expiring").unwrap().is_none());
        assert!(c.get(b"counter").unwrap().is_none());
        assert_eq!(&*c.get(b"rewrite").unwrap().unwrap(), b"new");
        assert!(c.delete(b"rewrite").unwrap());
        assert!(!c.delete(b"rewrite").unwrap());
        c.clear().unwrap();
        assert!(c.get(b"k\0").unwrap().is_none());
        assert_eq!(
            &*store.sessions.get(b"rewrite").unwrap().unwrap(),
            b"session"
        );
    }
}

#[test]
fn lock_deadlines_and_release() {
    for backend in [Backend::Memory, Backend::Lmdb] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&config(backend, &dir)).unwrap();
        let guard = store.lock(b"a").unwrap();
        let _other = store.lock(b"b").unwrap();
        assert!(matches!(store.lock(b"a"), Err(Error::Timeout)));
        drop(guard);
        assert!(store.lock(b"a").is_ok());
    }
}

#[test]
fn process_cache_updates_are_atomic() {
    for backend in [Backend::Memory, Backend::Lmdb] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&config(backend, &dir)).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..40 {
                        store.cache.increment(b"shared", 1, 0).unwrap();
                    }
                });
            }
        });
        assert_eq!(&*store.cache.get(b"shared").unwrap().unwrap(), b"160");
    }
}

#[test]
fn eviction_applies_only_to_expiring_cache_entries() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = config(Backend::Memory, &dir);
    options.cache_eviction = phrust_store::Eviction::EarliestExpiry;
    let store = Store::open(&options).unwrap();
    let value = vec![1; 350_000];
    store.cache.set(b"forever", &value, 0).unwrap();
    store.cache.set(b"soon", &value, 60).unwrap();
    assert!(matches!(
        store.cache.set(b"large", &vec![2; 750_000], 10),
        Err(Error::Full)
    ));
    assert!(store.cache.get(b"soon").unwrap().is_some());
    store.cache.set(b"later", &value, 120).unwrap();
    assert!(store.cache.get(b"forever").unwrap().is_some());
    assert!(store.cache.get(b"soon").unwrap().is_none());
    assert!(store.cache.get(b"later").unwrap().is_some());
    store.sessions.set(b"a", &value, 60).unwrap();
    store.sessions.set(b"b", &value, 60).unwrap();
    assert!(matches!(
        store.sessions.set(b"c", &value, 60),
        Err(Error::Full)
    ));
    assert!(store.sessions.get(b"a").unwrap().is_some());
    options.backend = Backend::Lmdb;
    options.path = Some(dir.path().into());
    assert!(options.validate(true).is_err());
}

#[test]
fn concurrent_lmdb_sets_are_durable_and_capacity_failures_preserve_other_keys() {
    let dir = tempfile::tempdir().unwrap();
    let options = config(Backend::Lmdb, &dir);
    let store = Store::open(&options).unwrap();
    let sync = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for id in 0..8 {
            let sync = &sync;
            let table = &store.sessions;
            scope.spawn(move || {
                for round in 0..12 {
                    sync.wait();
                    if id == 0 {
                        assert!(matches!(
                            table.set(&[id], &vec![1; 1 << 20], 60),
                            Err(Error::Lmdb(lmdb::Error::MapFull))
                        ));
                    } else {
                        table.set(&[id], &[round; 1024], 60).unwrap();
                        assert_eq!(table.get(&[id]).unwrap().unwrap().as_ref(), &[round; 1024]);
                    }
                }
            });
        }
    });
    drop(store);
    let reopened = Store::open(&options).unwrap();
    assert!(reopened.sessions.get(&[0]).unwrap().is_none());
    for id in 1..8 {
        assert_eq!(
            reopened.sessions.get(&[id]).unwrap().unwrap().as_ref(),
            &[11; 1024]
        );
    }
}
