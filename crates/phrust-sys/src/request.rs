//! Request storage shared with the SAPI. All offsets are computed before
//! publishing pointers, so growing the buffer while building it is safe.

use super::{RequestInfo, phrust_set_request_info};

/// Matches phrust_server_var in shim.h. The name immediately precedes the
/// value, with a NUL after each. Offsets are relative to the string buffer.
#[repr(C)]
#[derive(Debug)]
pub(super) struct ServerVar {
    name: usize,
    value: usize,
    value_len: usize,
}

#[derive(Default, Debug)]
pub(super) struct RequestBuffers {
    strings: Vec<u8>,
    vars: Vec<ServerVar>,
}

impl RequestBuffers {
    fn push(&mut self, value: &str) -> usize {
        let start = self.strings.len();
        // Keep the existing C string convention even for direct callers
        // supplying embedded NULs. The request body is binary and separate.
        self.strings
            .extend_from_slice(value.split_once('\0').map_or(value, |(s, _)| s).as_bytes());
        self.strings.push(0);
        start
    }

    /// The caller has deactivated the previous SAPI request. Neither vector
    /// may change again until deactivation or full request shutdown.
    pub(super) fn install(&mut self, info: &RequestInfo, content_length: usize) {
        self.strings.clear();
        self.vars.clear();
        self.vars.reserve(info.server_vars.len());

        // SG(request_info) contains mutable char pointers. Keep these
        // strings separate from the immutable values used for $_SERVER.
        let method = self.push(&info.method);
        let uri = self.push(&info.uri);
        let query = self.push(&info.query);
        let content_type = info.content_type.as_deref().map(|s| self.push(s));
        let cookies = info.cookies.as_deref().map(|s| self.push(s));
        let mut root = None;
        let mut script = None;
        for (key, text) in &info.server_vars {
            let name = self.push(key);
            let value = self.push(text);
            match key.as_str() {
                "DOCUMENT_ROOT" if root.is_none() => root = Some(value),
                "SCRIPT_FILENAME" if script.is_none() => script = Some(value),
                _ => {}
            }
            self.vars.push(ServerVar {
                name,
                value,
                value_len: self.strings.len() - value - 1,
            });
        }
        let base = self.strings.as_mut_ptr().cast::<std::ffi::c_char>();
        let ptr = |offset| base.wrapping_add(offset);
        let optional = |offset: Option<usize>| offset.map_or(std::ptr::null_mut(), ptr);
        // SAFETY: all offsets point to distinct, terminated strings within
        // the allocation. REQUEST owns both vectors on this thread until PHP
        // is done. The shim only stores pointers here and cannot bail out.
        unsafe {
            phrust_set_request_info(
                ptr(method),
                ptr(uri),
                ptr(query),
                optional(content_type),
                content_length,
                optional(cookies),
                optional(root),
                optional(script),
                base,
                self.vars.as_ptr(),
                self.vars.len(),
            );
        }
    }
}
