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

            if !respond(&mut stream, &request, config, exiting) {
                return 1;
            }
            if exiting {
                return 0;
            }
        }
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
) -> bool {
    let http = phrust_php::HttpRequest {
        method: request.method.clone(),
        uri: request.uri.clone(),
        query: request.query.clone(),
        headers: request.headers.clone(),
        body: request.body.clone(),
        remote_addr: request.remote_addr.clone(),
    };

    // On its last request the child runs PHP's full shutdown, so sessions are
    // written back and shutdown functions fire. On any other request that would
    // free the request arena and destroy the booted application.
    let end = if exiting {
        phrust_php::RequestEnd::Final
    } else {
        phrust_php::RequestEnd::Reuse
    };

    let response = match phrust_php::serve(&http, &config.handler_script, end) {
        Ok(response) => response,
        Err(error) => {
            let _ = stream.write_all(&encode(&Frame::Fatal(error.to_string())));
            return false;
        }
    };

    let frames = [
        Frame::ResponseHead {
            status: response.status,
            headers: response.headers,
        },
        Frame::ResponseChunk(response.body),
        Frame::ResponseEnd {
            child_exiting: exiting,
        },
    ];

    for frame in &frames {
        if stream.write_all(&encode(frame)).is_err() {
            return false;
        }
    }
    true
}
