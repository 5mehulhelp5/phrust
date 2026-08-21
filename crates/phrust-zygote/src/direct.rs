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

/// Ceilings for the request parser.
///
/// A child is a single blocking thread, so a request that never finishes parks
/// that child for good. These bounds turn "hostile or broken client" into a
/// closed connection instead of a hung or dead worker.
mod limit {
    use std::time::Duration;
    /// Longest a single read may block. A client that connects and then says
    /// nothing must not hold a child forever.
    pub const IDLE: Duration = Duration::from_secs(30);
    /// Largest request body accepted, from `Content-Length`. Larger is refused
    /// before a byte is allocated, so a fictional length cannot exhaust memory.
    pub const BODY: usize = 32 * 1024 * 1024;
    /// Largest single header line.
    pub const HEADER_LINE: u64 = 16 * 1024;
    /// Most header lines in one request.
    pub const HEADERS: usize = 200;
    /// Largest request line (`GET ...long-url... HTTP/1.1`).
    pub const REQUEST_LINE: u64 = 16 * 1024;
}

/// The idle timeout applied to a child's connections.
pub(crate) fn idle_timeout() -> std::time::Duration {
    limit::IDLE
}

/// How reading one request ended.
pub(crate) enum ReadOutcome {
    /// A complete request.
    Request(Box<HttpRequest>),
    /// The client is finished, or the connection failed; drop it silently.
    Disconnect,
    /// The request was malformed or over a limit. Answer `status`, then close —
    /// keep-alive cannot continue on a stream we could not fully parse.
    Reject(u16),
}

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

/// Reads one request, enforcing [`limit`].
///
/// The idle timeout is applied by the caller on the underlying stream; the
/// length caps are applied here. A `Reject` means the stream is no longer
/// trustworthy — the body may be half-read — so the caller must close after
/// answering rather than keep the connection alive.
pub(crate) fn read_request(reader: &mut BufReader<TcpStream>) -> ReadOutcome {
    // Request line, length-capped so a client cannot stream an endless URL.
    let mut line = String::new();
    match reader.take(limit::REQUEST_LINE).read_line(&mut line) {
        Ok(0) => return ReadOutcome::Disconnect,
        Ok(_) => {}
        Err(_) => return ReadOutcome::Disconnect,
    }
    if !line.ends_with('\n') {
        // Filled the cap without a line ending: the request line is too long.
        return ReadOutcome::Reject(414);
    }

    let mut parts = line.trim_end().split(' ');
    let (method, target) = match (parts.next(), parts.next()) {
        (Some(m), Some(t)) if !m.is_empty() && !t.is_empty() => (m.to_owned(), t.to_owned()),
        _ => return ReadOutcome::Reject(400),
    };
    let version = parts.next().unwrap_or("HTTP/1.1").trim().to_owned();
    // A request target is a single token beginning with '/', '*', or a scheme.
    // Rejecting anything else stops a line that merely happens to have three
    // words ("not a request") from being read as a request.
    if !(target.starts_with('/') || target == "*" || target.contains("://")) {
        return ReadOutcome::Reject(400);
    }
    // The version, if any real client sent one, is HTTP/x.y.
    if !(version.is_empty() || version.starts_with("HTTP/")) {
        return ReadOutcome::Reject(400);
    }

    let mut headers = Vec::new();
    loop {
        if headers.len() >= limit::HEADERS {
            return ReadOutcome::Reject(431);
        }
        let mut header = String::new();
        match reader.by_ref().take(limit::HEADER_LINE).read_line(&mut header) {
            Ok(0) => return ReadOutcome::Disconnect,
            Ok(_) => {}
            Err(_) => return ReadOutcome::Disconnect,
        }
        if !header.ends_with('\n') {
            return ReadOutcome::Reject(431);
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
        // A header without a colon is skipped rather than guessed at, so nothing
        // downstream sees a header phrust invented.
    }

    // Chunked bodies are not decoded. Accepting the request while leaving the
    // chunk framing on the socket would let the next "request" be read out of
    // this one's body — the request-smuggling shape. Refuse instead.
    if headers
        .iter()
        .any(|(name, value)| name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked"))
    {
        return ReadOutcome::Reject(411);
    }

    let length = match headers.iter().find(|(name, _)| name == "content-length") {
        None => 0,
        Some((_, value)) => match value.parse::<usize>() {
            Ok(n) if n <= limit::BODY => n,
            Ok(_) => return ReadOutcome::Reject(413),
            Err(_) => return ReadOutcome::Reject(400),
        },
    };
    let mut body = vec![0u8; length];
    if length > 0 && reader.read_exact(&mut body).is_err() {
        // Declared a body and did not deliver it: the stream is unusable.
        return ReadOutcome::Disconnect;
    }

    let keep_alive = match headers
        .iter()
        .find(|(name, _)| name == "connection")
        .map(|(_, value)| value.to_ascii_lowercase())
        .as_deref()
    {
        Some("close") => false,
        Some("keep-alive") => true,
        // HTTP/1.1 keeps the connection open unless told otherwise; 1.0 does not.
        _ => version != "HTTP/1.0",
    };

    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_owned(), query.to_owned()),
        None => (target, String::new()),
    };

    ReadOutcome::Request(Box::new(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
        keep_alive,
    }))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};

    /// Feeds `raw` to the parser over a real socket pair and returns the outcome.
    ///
    /// A loopback pair rather than a Cursor, because the parser reads a
    /// `BufReader<TcpStream>` and the limits interact with how a stream yields.
    fn parse(raw: &[u8]) -> ReadOutcome {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let raw = raw.to_vec();
        let sender = std::thread::spawn(move || {
            let mut client = TcpStream::connect(addr).unwrap();
            client.write_all(&raw).unwrap();
            // Hold the connection open so a well-formed request is not cut short,
            // but shut down writes so the parser sees EOF if it reads past.
            client.shutdown(std::net::Shutdown::Write).ok();
            std::thread::sleep(std::time::Duration::from_millis(50));
        });
        let (server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let outcome = read_request(&mut BufReader::new(server));
        sender.join().ok();
        outcome
    }

    fn request(raw: &[u8]) -> HttpRequest {
        match parse(raw) {
            ReadOutcome::Request(request) => *request,
            other => panic!("expected a request, got {}", label(&other)),
        }
    }

    fn label(outcome: &ReadOutcome) -> String {
        match outcome {
            ReadOutcome::Request(_) => "Request".into(),
            ReadOutcome::Disconnect => "Disconnect".into(),
            ReadOutcome::Reject(status) => format!("Reject({status})"),
        }
    }

    #[test]
    fn a_plain_get_parses() {
        let request = request(b"GET /page?x=1 HTTP/1.1\r\nHost: a\r\n\r\n");
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/page");
        assert_eq!(request.query, "x=1");
        assert!(request.keep_alive, "HTTP/1.1 defaults to keep-alive");
    }

    #[test]
    fn a_post_body_is_read_to_its_declared_length() {
        let request = request(b"POST /f HTTP/1.1\r\nContent-Length: 5\r\n\r\nhello");
        assert_eq!(request.body, b"hello");
    }

    #[test]
    fn a_body_larger_than_the_cap_is_refused_before_allocation() {
        // The number is fictional; the point is that a huge Content-Length is
        // rejected on the header, never turned into an allocation.
        let outcome = parse(b"POST /f HTTP/1.1\r\nContent-Length: 999999999999\r\n\r\n");
        assert!(matches!(outcome, ReadOutcome::Reject(413)), "{}", label(&outcome));
    }

    #[test]
    fn a_chunked_body_is_refused_rather_than_desynced() {
        // Decoding is not implemented; accepting it would leave chunk framing on
        // the socket to be read as the next request. That is request smuggling.
        let outcome = parse(b"POST /f HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n");
        assert!(matches!(outcome, ReadOutcome::Reject(411)), "{}", label(&outcome));
    }

    #[test]
    fn too_many_headers_are_refused() {
        let mut raw = b"GET / HTTP/1.1\r\n".to_vec();
        for i in 0..(limit::HEADERS + 5) {
            raw.extend_from_slice(format!("X-H-{i}: v\r\n").as_bytes());
        }
        raw.extend_from_slice(b"\r\n");
        assert!(matches!(parse(&raw), ReadOutcome::Reject(431)));
    }

    #[test]
    fn an_over_long_header_line_is_refused() {
        let mut raw = b"GET / HTTP/1.1\r\nX-Big: ".to_vec();
        raw.extend(std::iter::repeat_n(b'a', (limit::HEADER_LINE as usize) + 10));
        raw.extend_from_slice(b"\r\n\r\n");
        assert!(matches!(parse(&raw), ReadOutcome::Reject(431)));
    }

    #[test]
    fn an_over_long_request_line_is_refused() {
        let mut raw = b"GET /".to_vec();
        raw.extend(std::iter::repeat_n(b'a', (limit::REQUEST_LINE as usize) + 10));
        raw.extend_from_slice(b" HTTP/1.1\r\n\r\n");
        assert!(matches!(parse(&raw), ReadOutcome::Reject(414)));
    }

    #[test]
    fn a_garbage_request_line_is_rejected_not_disconnected() {
        // A client that says something, but not a request, gets a 400 — distinct
        // from one that says nothing and is dropped.
        assert!(matches!(parse(b"not a request\r\n\r\n"), ReadOutcome::Reject(400)));
    }

    #[test]
    fn an_empty_connection_is_a_disconnect() {
        assert!(matches!(parse(b""), ReadOutcome::Disconnect));
    }

    #[test]
    fn connection_close_is_honoured() {
        let request = request(b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n");
        assert!(!request.keep_alive);
    }

    #[test]
    fn http_1_0_defaults_to_no_keep_alive() {
        let request = request(b"GET / HTTP/1.0\r\n\r\n");
        assert!(!request.keep_alive);
    }
}
