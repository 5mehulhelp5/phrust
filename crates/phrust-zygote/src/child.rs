//! A forked child: accepts connections and runs PHP, one request at a time.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};

use phrust_proto::{Frame, HEADER_LEN, PhpRequest, decode, encode, payload_len};

use crate::zygote::ZygoteConfig;

/// Serves requests until the child's limit is reached. Returns a process exit code.
pub(crate) fn serve(listener: &UnixListener, config: &ZygoteConfig) -> i32 {
    let mut served: u32 = 0;

    loop {
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) => {
                eprintln!("phrust child: accept failed: {error}");
                return 1;
            }
        };

        // Ends when the master closes this connection.
        while let Some(request) = read_request(&mut stream) {
            served += 1;
            let exiting = config.requests_per_child != 0 && served >= config.requests_per_child;

            match respond(&mut stream, &request, config, exiting) {
                Outcome::Continue => {}
                Outcome::Exit => return 0,
                Outcome::Abort => return 1,
            }
        }
    }
}

/// What a child does after serving one request.
enum Outcome {
    /// Serve another request.
    Continue,
    /// Exit cleanly; the zygote forks a replacement.
    Exit,
    /// The connection failed; exit with an error.
    Abort,
}

/// Decides which script this request runs, refusing anything outside the root.
fn resolve_script(request: &PhpRequest, config: &ZygoteConfig) -> Option<std::path::PathBuf> {
    if request.script_filename.is_empty() {
        // Single-handler mode: the master names no script.
        return Some(config.handler_script.clone());
    }
    let script = std::path::PathBuf::from(&request.script_filename)
        .canonicalize()
        .ok()?;
    match &config.docroot {
        // Defence in depth: the master already refused anything outside the
        // root, and the child refuses it a second time.
        Some(docroot) => docroot
            .canonicalize()
            .ok()
            .filter(|root| script.starts_with(root))
            .map(|_| script),
        None => None,
    }
}

fn read_request(stream: &mut UnixStream) -> Option<PhpRequest> {
    let mut header = [0u8; HEADER_LEN];
    stream.read_exact(&mut header).ok()?;
    let mut payload = vec![0u8; payload_len(&header)];
    stream.read_exact(&mut payload).ok()?;
    match decode(&payload).ok()? {
        Frame::Request(request) => Some(request),
        _ => None,
    }
}

fn respond(
    stream: &mut UnixStream,
    request: &PhpRequest,
    config: &ZygoteConfig,
    exiting: bool,
) -> Outcome {
    // The master resolved which script to run. Validate it anyway: the child
    // should not execute a path outside the document root even if the master
    // asks it to, because that check is cheap and the consequence is arbitrary
    // code execution.
    let script = match resolve_script(request, config) {
        Some(script) => script,
        None => {
            let _ = stream.write_all(&encode(&Frame::ResponseHead {
                status: 404,
                headers: vec![("content-type".into(), "text/plain; charset=utf-8".into())],
            }));
            let _ = stream.write_all(&encode(&Frame::ResponseChunk(b"404 Not Found".to_vec())));
            let _ = stream.write_all(&encode(&Frame::ResponseEnd {
                child_exiting: exiting,
            }));
            return if exiting { Outcome::Exit } else { Outcome::Continue };
        }
    };

    let http = phrust_php::HttpRequest {
        method: request.method.clone(),
        uri: request.uri.clone(),
        query: request.query.clone(),
        headers: request.headers.clone(),
        body: request.body.clone(),
        remote_addr: request.remote_addr.clone(),
        script_name: request.script_name.clone(),
        path_info: request.path_info.clone(),
    };

    // On its last request the child runs PHP's full shutdown, so sessions are
    // written back and shutdown functions fire. On any other request that would
    // free the request arena and destroy the booted application.
    let end = if exiting {
        phrust_php::RequestEnd::Final
    } else {
        phrust_php::RequestEnd::Reuse
    };

    let served = match phrust_php::serve(&http, &script, end) {
        Ok(served) => served,
        Err(error) => {
            // phrust itself failed - an unresolvable script path, say. PHP
            // produced nothing, so there is no response to send.
            let _ = stream.write_all(&encode(&Frame::Fatal(error.to_string())));
            return Outcome::Abort;
        }
    };

    // A PHP fatal still produces a response, but this child must not serve
    // another request afterwards.
    let child_exiting = exiting || served.php_failed;

    let frames = [
        Frame::ResponseHead {
            status: served.parts.status,
            headers: served.parts.headers,
        },
        Frame::ResponseChunk(served.parts.body),
        Frame::ResponseEnd { child_exiting },
    ];

    for frame in &frames {
        if stream.write_all(&encode(frame)).is_err() {
            return Outcome::Abort;
        }
    }

    if child_exiting {
        Outcome::Exit
    } else {
        Outcome::Continue
    }
}
