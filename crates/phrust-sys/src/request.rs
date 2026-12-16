//! Request storage shared with the SAPI. All offsets are computed before
//! publishing pointers, so growing the buffer while building it is safe.

use super::{RequestInfo, phrust_set_request_info};

/// How the handler wants to receive the next request.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RequestFormat {
    /// Standard worker with a full CGI environment.
    Cgi,
    /// Worker with a native request object and minimal server variables.
    Native,
}

/// HTTP data used in place of CGI variables for the opt-in worker.
pub struct NativeInput {
    /// Header names and values in wire order, including duplicates.
    pub headers: Vec<(String, String)>,
    /// Address of the connecting peer.
    pub remote_addr: String,
    /// Root for per-directory PHP settings.
    pub document_root: String,
    /// Resolved path for per-directory PHP settings.
    pub script_filename: String,
    /// Virtual script path for framework base URL detection.
    pub script_name: String,
    /// Extra path following the script name.
    pub path_info: String,
}

/// Input delivered to a worker after its handler has chosen a format.
pub struct WorkerRequest {
    /// Common PHP request state, including the body.
    pub info: RequestInfo,
    /// Present only when skipping CGI variable construction.
    pub native: Option<NativeInput>,
}

impl From<RequestInfo> for WorkerRequest {
    fn from(info: RequestInfo) -> Self {
        Self { info, native: None }
    }
}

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
    pub(super) fn install(
        &mut self,
        info: &RequestInfo,
        body: &[u8],
        native: Option<&NativeInput>,
    ) {
        self.strings.clear();
        self.vars.clear();
        let fields = native.map_or(&info.server_vars, |input| &input.headers);
        self.vars.reserve(fields.len());

        // SG(request_info) contains mutable char pointers. Keep these
        // strings separate from the immutable values used for $_SERVER.
        let method = self.push(&info.method);
        let uri = self.push(&info.uri);
        let query = self.push(&info.query);
        let content_type = info.content_type.as_deref().map(|s| self.push(s));
        let cookies = info.cookies.as_deref().map(|s| self.push(s));
        let remote_addr = native.map(|input| self.push(&input.remote_addr));
        let script_name = native.map(|input| self.push(&input.script_name));
        let path_info = native.map(|input| self.push(&input.path_info));
        let mut root = native.map(|input| self.push(&input.document_root));
        let mut script = native.map(|input| self.push(&input.script_filename));
        for (key, text) in fields {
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
        // the allocation. REQUEST owns both vectors and the body on this
        // thread until SAPI deactivation. PHP reads body bytes only inside
        // the handler. The shim only stores pointers here and cannot bail out.
        unsafe {
            phrust_set_request_info(
                ptr(method),
                ptr(uri),
                ptr(query),
                optional(content_type),
                body.len(),
                optional(cookies),
                optional(root),
                optional(script),
                base,
                self.vars.as_ptr(),
                self.vars.len(),
                optional(remote_addr),
                body.as_ptr(),
                optional(script_name),
                optional(path_info),
            );
        }
    }
}
