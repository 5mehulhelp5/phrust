//! C owns the input slices. Rust owns a read result until C has copied it
//! into a zend_string. No PHP calls (and hence no bailouts) inside Rust.
use phrust_store::{Lease, Result, Table, current};
use std::cell::RefCell;
use std::ffi::c_int;
use std::sync::Arc;

thread_local! {
    static OUTPUT: RefCell<Option<Arc<[u8]>>> = const { RefCell::new(None) };
    static NATIVE: RefCell<Option<Lease>> = const { RefCell::new(None) };
    static FRAMEWORK: RefCell<Option<Lease>> = const { RefCell::new(None) };
}

// Matches the by-value view in store.h. Only C constructs input views and
// guarantees their lifetime for the duration of one synchronous call.
#[repr(C)]
struct Bytes {
    ptr: *const u8,
    len: usize,
}

impl Bytes {
    fn slice(&self) -> &[u8] {
        // SAFETY: C passes ZSTR_VAL and ZSTR_LEN of a live zend_string,
        // including a non-null data pointer for an empty string.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

fn run(f: impl FnOnce() -> Result<c_int>) -> c_int {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => {
            eprintln!("phrust store: {error}");
            -1
        }
        Err(_) => -1,
    }
}

const CACHE: c_int = 0;
const SESSION: c_int = 1;
const FRAMEWORK_SESSION: c_int = 2;

fn access<T>(scope: c_int, key: &[u8], f: impl FnOnce(&Table, &[u8]) -> Result<T>) -> Result<T> {
    let store = current()?;
    if scope == CACHE {
        return f(&store.cache, key);
    }
    let prefixed;
    let (slot, key) = if scope == FRAMEWORK_SESSION {
        if key.is_empty() || key.len() > 470 {
            return Err(phrust_store::Error::Key);
        }
        prefixed = [b"framework:".as_slice(), key].concat();
        (&FRAMEWORK, prefixed.as_slice())
    } else {
        (&NATIVE, key)
    };
    slot.with_borrow_mut(|lease| {
        if lease.as_ref().map(Lease::key) != Some(key) {
            // Regeneration may change the ID. Never hold two locks in sequence.
            *lease = None;
            *lease = Some(store.lock(key)?);
        }
        f(&store.sessions, key)
    })
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_configured() -> bool {
    phrust_store::configured()
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_close(scope: c_int) {
    if scope == SESSION {
        NATIVE.set(None);
    } else {
        FRAMEWORK.set(None);
    }
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_release() {
    OUTPUT.set(None);
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_read(scope: c_int, key: Bytes, out: &mut Bytes) -> c_int {
    run(|| {
        let value = access(scope, key.slice(), |table, k| table.get(k))?;
        let Some(value) = value else {
            return Ok(0);
        };
        *out = Bytes {
            ptr: value.as_ptr(),
            len: value.len(),
        };
        OUTPUT.set(Some(value));
        Ok(1)
    })
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_write(scope: c_int, key: Bytes, val: Bytes, ttl: i64) -> c_int {
    run(|| {
        if scope != CACHE && ttl <= 0 {
            return Err(phrust_store::Error::Ttl);
        }
        access(scope, key.slice(), |table, k| {
            table.set(k, val.slice(), ttl)
        })?;
        Ok(1)
    })
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_add(key: Bytes, val: Bytes, ttl: i64) -> c_int {
    run(|| Ok(current()?.cache.add(key.slice(), val.slice(), ttl)?.into()))
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_delete(scope: c_int, key: Bytes) -> c_int {
    run(|| Ok(access(scope, key.slice(), |table, k| table.delete(k))?.into()))
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_validate(key: Bytes) -> c_int {
    run(|| Ok(current()?.sessions.get(key.slice())?.is_some().into()))
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_gc() -> c_int {
    run(|| Ok(current()?.sessions.gc()? as c_int))
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_increment(key: Bytes, delta: i64, ttl: i64, value: &mut i64) -> c_int {
    run(|| {
        let n = current()?.cache.increment(key.slice(), delta, ttl)?;
        // The FFI caller owns this output location.
        *value = n;
        Ok(1)
    })
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_touch(key: Bytes, ttl: i64) -> c_int {
    run(|| Ok(current()?.cache.touch(key.slice(), ttl)?.into()))
}

#[unsafe(no_mangle)]
extern "C" fn phrust_store_clear() -> c_int {
    run(|| {
        current()?.cache.clear()?;
        Ok(1)
    })
}
