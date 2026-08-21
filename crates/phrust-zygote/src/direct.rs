//! A child that owns its own listening socket.
//!
//! In worker mode the application does its own routing, so the master has
//! nothing to decide: it was accepting a connection, parsing the request,
//! opening a Unix socket to a child, framing the request, waiting, decoding the
//! response and copying the body out again. Profiled under load that cost more
//! than two cores while the children sat idle a quarter of the time waiting to
//! be handed work.
//!
//! Here every child binds the same address with `SO_REUSEPORT` and the kernel
//! distributes connections between them. A child pulls its own work instead of
//! waiting to be pushed, and the request never crosses a process boundary.
//!
//! The HTTP here is deliberately small — HTTP/1.1, `Content-Length` bodies,
//! keep-alive — because a child must not start threads after `fork()`, which
//! rules out the async stack the master uses. Anything a child cannot parse is
//! answered with a status rather than guessed at.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::{FromRawFd, IntoRawFd};
use std::path::Path;

use phrust_routing::{Resolution, Routing, resolve};

/// Binds `addr` with `SO_REUSEPORT`, so every child can bind the same one.
///
/// `SO_REUSEPORT` is what makes this work at all: without it the second child
/// to bind gets `EADDRINUSE`. With it the kernel hashes each incoming
/// connection to one listener, which is the load balancing the master used to
/// do by hand.
pub(crate) fn bind_reuseport(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let domain = match addr {
        SocketAddr::V4(_) => libc::AF_INET,
        SocketAddr::V6(_) => libc::AF_INET6,
    };

    // SAFETY: a plain socket(2); the fd is adopted by TcpListener below, or
    // closed on the error paths.
    let fd = unsafe { libc::socket(domain, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let enable: libc::c_int = 1;
    for option in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
        // SAFETY: `fd` is open and `enable` outlives the call.
        let rc = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                option,
                std::ptr::addr_of!(enable).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            let error = std::io::Error::last_os_error();
            // SAFETY: `fd` is open and not yet owned by anything else.
            unsafe { libc::close(fd) };
            return Err(error);
        }
    }

    // Bind through the std types rather than hand-rolling sockaddr layout.
    let listener = {
        // SAFETY: `fd` is an open, unowned socket.
        let socket = unsafe { std::net::TcpStream::from_raw_fd(fd) };
        let fd = socket.into_raw_fd();
        bind_and_listen(fd, addr)?;
        // SAFETY: `fd` is bound and listening, and ownership moves here.
        unsafe { TcpListener::from_raw_fd(fd) }
    };
    Ok(listener)
}

fn bind_and_listen(fd: libc::c_int, addr: SocketAddr) -> std::io::Result<()> {
    let (storage, len) = sockaddr(addr);
    // SAFETY: `storage` is a correctly sized sockaddr for `len`.
    let rc = unsafe { libc::bind(fd, std::ptr::addr_of!(storage).cast(), len) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // A deep backlog matters here: with no master in front, a burst lands
    // straight on the child's accept queue.
    // SAFETY: `fd` is a bound socket.
    if unsafe { libc::listen(fd, 1024) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn sockaddr(addr: SocketAddr) -> (libc::sockaddr_storage, libc::socklen_t) {
    let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    match addr {
        SocketAddr::V4(v4) => {
            let target = std::ptr::addr_of_mut!(storage).cast::<libc::sockaddr_in>();
            // SAFETY: storage is large enough for sockaddr_in.
            unsafe {
                (*target).sin_family = libc::AF_INET as libc::sa_family_t;
                (*target).sin_port = v4.port().to_be();
                (*target).sin_addr.s_addr = u32::from_ne_bytes(v4.ip().octets());
            }
            (storage, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t)
        }
        SocketAddr::V6(v6) => {
            let target = std::ptr::addr_of_mut!(storage).cast::<libc::sockaddr_in6>();
            // SAFETY: storage is large enough for sockaddr_in6.
            unsafe {
                (*target).sin6_family = libc::AF_INET6 as libc::sa_family_t;
                (*target).sin6_port = v6.port().to_be();
                (*target).sin6_addr.s6_addr = v6.ip().octets();
            }
            (storage, std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t)
        }
    }
}

/// One parsed HTTP/1.1 request.
pub(crate) struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub keep_alive: bool,
}

/// Reads one request. `None` means the peer is finished or unintelligible.
pub(crate) fn read_request(reader: &mut BufReader<TcpStream>) -> Option<HttpRequest> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut parts = line.trim_end().split(' ');
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let version = parts.next().unwrap_or("HTTP/1.1").to_owned();
    if method.is_empty() || target.is_empty() {
        return None;
    }

    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        // A header without a colon is malformed; skipping it rather than
        // guessing keeps anything downstream from seeing a header phrust
        // invented.
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }

    let length: usize = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if length > 0 && reader.read_exact(&mut body).is_err() {
        return None;
    }

    let connection = headers
        .iter()
        .find(|(name, _)| name == "connection")
        .map(|(_, value)| value.to_ascii_lowercase());
    let keep_alive = match connection.as_deref() {
        Some("close") => false,
        Some("keep-alive") => true,
        // HTTP/1.1 keeps the connection open unless told otherwise; 1.0 does not.
        _ => version.trim() != "HTTP/1.0",
    };

    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_owned(), query.to_owned()),
        None => (target, String::new()),
    };

    Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
        keep_alive,
    })
}

/// Writes a complete response.
pub(crate) fn write_response(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
    keep_alive: bool,
) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(body.len() + 256);
    out.extend_from_slice(format!("HTTP/1.1 {status} {}\r\n", reason(status)).as_bytes());
    for (name, value) in headers {
        // The framing is phrust's to decide, so an application that sets its
        // own would produce two of them.
        if name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("connection") {
            continue;
        }
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(format!("content-length: {}\r\n", body.len()).as_bytes());
    out.extend_from_slice(if keep_alive {
        b"connection: keep-alive\r\n"
    } else {
        b"connection: close\r\n"
    });
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
    // One write for head and body together: two would be two syscalls, and at
    // this level that is the cost being removed.
    stream.write_all(&out)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

/// Serves a static file or a refusal without involving PHP.
///
/// Returns `true` when the request was answered here.
pub(crate) fn serve_without_php(
    stream: &mut TcpStream,
    docroot: Option<&Path>,
    index: &str,
    routing: &Routing,
    request: &HttpRequest,
) -> Option<Resolution> {
    let Some(docroot) = docroot else {
        // No document root: every request runs the child's fixed handler, and
        // there is nothing to resolve.
        return None;
    };

    match resolve(docroot, &request.path, index, routing) {
        Resolution::Script {
            path,
            script_name,
            path_info,
            query,
        } => Some(Resolution::Script {
            path,
            script_name,
            path_info,
            query,
        }),
        Resolution::Static { path } => {
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let headers = vec![(
                        "content-type".to_owned(),
                        phrust_routing::content_type(&path).to_owned(),
                    )];
                    let _ = write_response(stream, 200, &headers, &bytes, request.keep_alive);
                }
                Err(_) => {
                    let _ = write_response(stream, 404, &[], b"Not Found\n", request.keep_alive);
                }
            }
            None
        }
        Resolution::NotFound => {
            let _ = write_response(stream, 404, &[], b"Not Found\n", request.keep_alive);
            None
        }
    }
}
