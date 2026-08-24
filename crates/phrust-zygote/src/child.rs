//! A forked child: accepts connections and runs PHP, one request at a time.

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::rc::Rc;

use phrust_proto::{Frame, HEADER_LEN, PhpRequest, decode, encode, payload_len};

use crate::isolation::Isolation;
use crate::zygote::ZygoteConfig;

/// Serves requests until the child's limit is reached. Returns a process exit code.
pub(crate) fn serve(listener: &UnixListener, config: &ZygoteConfig) -> i32 {
    if config.isolation.needs_worker_script() {
        // With its own socket the child never speaks to the master at all.
        if let Some(addr) = config.direct_listen {
            return serve_worker_direct(addr, config);
        }
        return serve_worker(listener, config);
    }
    serve_per_request(listener, config)
}

/// Serves worker mode from the child's own listening socket.
///
/// Same contract as [`serve_worker`] — the application boots once and drives
/// the loop — but the requests arrive over TCP the child accepted itself rather
/// than over a Unix socket the master connected. Static files and refusals are
/// answered here without waking PHP, exactly as the master would have.
fn serve_worker_direct(addr: std::net::SocketAddr, config: &ZygoteConfig) -> i32 {
    let Some(script) = config.worker_script.clone() else {
        eprintln!("phrust: worker mode needs a worker script");
        return 1;
    };
    let Some(script) = script.to_str().map(str::to_owned) else {
        eprintln!("phrust: worker script path is not valid UTF-8");
        return 1;
    };

    let listener = match crate::direct::bind_reuseport(addr) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("phrust child: cannot bind {addr}: {error}");
            return 1;
        }
    };

    // The connection outlives a single request (keep-alive), and the worker
    // script outlives every connection.
    type Held = Option<(
        std::io::BufReader<crate::direct::TimedStream>,
        std::net::TcpStream,
        String,
    )>;
    let held: Rc<RefCell<Held>> = Rc::new(RefCell::new(None));
    let alive = Rc::new(Cell::new(true));
    let served = Rc::new(Cell::new(0u32));
    let limit = config.requests_per_child;

    let docroot = config.docroot.clone();
    let index = config.index.clone();
    let routing = config.routing.clone();
    let handler = config.handler_script.clone();

    let incoming = Rc::clone(&held);
    let counter = Rc::clone(&served);
    let keep = Rc::clone(&alive);
    let outgoing = Rc::clone(&held);
    let keep_out = Rc::clone(&alive);
    let mut fork_here = crate::preboot::Once::new(config.preboot);
    let pool_size = config.children;

    // Taken here, not earlier: everything phrust opens for itself — this
    // listener, its clone — must be on the `before` side, or phrust's own
    // descriptors read as ones the worker script opened.
    if config.preboot {
        crate::preboot::snapshot_before_boot();
    }

    let result = phrust_php::run_worker(
        &script,
        move || {
            loop {
                if fork_here.take() {
                    let crate::preboot::Role::Child = crate::preboot::fork_pool_here(pool_size);
                }
                if limit != 0 && counter.get() >= limit {
                    return None;
                }

                if incoming.borrow().is_none() {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            let Ok(writer) = stream.try_clone() else { continue };
                            // Small responses are the common case and Nagle
                            // would delay every one of them by 40ms.
                            let _ = stream.set_nodelay(true);
                            // A blocking child must not park forever on a client
                            // that connects and says nothing, nor on one that
                            // dribbles a request out forever. TimedStream owns
                            // both bounds; see direct::Deadlines.
                            *incoming.borrow_mut() = Some((
                                std::io::BufReader::new(crate::direct::TimedStream::new(stream)),
                                writer,
                                peer.ip().to_string(),
                            ));
                        }
                        Err(error) => {
                            eprintln!("phrust child: accept failed: {error}");
                            return None;
                        }
                    }
                }

                let outcome = {
                    let mut borrowed = incoming.borrow_mut();
                    let (reader, _, _) = borrowed.as_mut().expect("just accepted");
                    crate::direct::read_request(reader, &crate::direct::Deadlines::default())
                };

                let request = match outcome {
                    crate::direct::ReadOutcome::Request(request) => *request,
                    crate::direct::ReadOutcome::Disconnect => {
                        *incoming.borrow_mut() = None;
                        continue;
                    }
                    crate::direct::ReadOutcome::Reject(status) => {
                        // Answer the error, then close: a stream we could not
                        // fully parse cannot safely carry another request.
                        if let Some((_, writer, _)) = incoming.borrow_mut().as_mut() {
                            let _ = crate::direct::write_response(
                                writer, status, &[], b"", false,
                            );
                        }
                        *incoming.borrow_mut() = None;
                        continue;
                    }
                };
                let remote_addr = incoming
                    .borrow()
                    .as_ref()
                    .map(|(_, _, peer)| peer.clone())
                    .unwrap_or_default();
                keep.set(request.keep_alive);

                // Static files and refusals never reach PHP.
                let resolved = {
                    let mut borrowed = incoming.borrow_mut();
                    let (_, writer, _) = borrowed.as_mut().expect("connection is held");
                    crate::direct::serve_without_php(
                        writer,
                        docroot.as_deref(),
                        &index,
                        &routing,
                        &request,
                    )
                };

                let (script_path, script_name, path_info, rewritten_query) = match resolved {
                    Some(phrust_routing::Resolution::Script {
                        path,
                        script_name,
                        path_info,
                        query,
                        ..
                    }) => (path, script_name, path_info, query),
                    _ => {
                        if docroot.is_none() {
                            // Single-handler mode: nothing is resolved per
                            // request, so this arm is every request rather than
                            // an unusual one. The connection must survive until
                            // the response is written — dropping it here left
                            // PHP running to completion, side effects and all,
                            // with nowhere to send the answer. It is closed
                            // after the write instead, where keep-alive is
                            // already handled.
                            counter.set(counter.get() + 1);
                            let info = phrust_php::HttpRequest {
                                method: request.method,
                                uri: request.path,
                                query: request.query,
                                headers: request.headers,
                                body: request.body,
                                remote_addr,
                                script_name: String::new(),
                                path_info: String::new(),
                            };
                            return phrust_php::request_info(&info, &handler).ok();
                        }
                        // Already answered without PHP — a static file or a
                        // refusal. If the client is done, drop it.
                        if !request.keep_alive {
                            *incoming.borrow_mut() = None;
                        }
                        continue;
                    }
                };

                counter.set(counter.get() + 1);
                let info = phrust_php::HttpRequest {
                    method: request.method,
                    uri: request.path,
                    // A fallback script is told which path it was asked for.
                    query: rewritten_query.unwrap_or(request.query),
                    headers: request.headers,
                    body: request.body,
                    remote_addr,
                    script_name,
                    path_info,
                };
                return phrust_php::request_info(&info, &script_path).ok();
            }
        },
        move |parts| {
            let mut borrowed = outgoing.borrow_mut();
            let Some((_, writer, _)) = borrowed.as_mut() else {
                return;
            };
            let keep_alive = keep_out.get();
            if crate::direct::write_response(
                writer,
                parts.status,
                &parts.headers,
                &parts.body,
                keep_alive,
            )
            .is_err()
                || !keep_alive
            {
                *borrowed = None;
            }
        },
    );

    if let Err(error) = result {
        eprintln!("phrust child: worker script failed: {error}");
        return 1;
    }
    0
}

/// Serves with the application in charge: it boots once and loops.
///
/// The child hands `phrust_handle_request()` two closures — one that blocks for
/// the next request, one that sends the response — and the PHP script's own
/// `while` loop drives everything. Nothing between requests rebuilds the
/// application.
fn serve_worker(listener: &UnixListener, config: &ZygoteConfig) -> i32 {
    let Some(script) = config.worker_script.clone() else {
        eprintln!("phrust: worker mode needs a worker script");
        return 1;
    };
    let Some(script) = script.to_str().map(str::to_owned) else {
        eprintln!("phrust: worker script path is not valid UTF-8");
        return 1;
    };
    let listener = match listener.try_clone() {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("phrust child: cannot clone listener: {error}");
            return 1;
        }
    };

    // The worker script boots the application once and then loops, so it must
    // outlive any single connection. The master opens a fresh connection per
    // request, so accepting happens *inside* the loop's request source: an EOF
    // means "that client is done", not "the application is done".
    let stream: Rc<RefCell<Option<UnixStream>>> = Rc::new(RefCell::new(None));
    let served = Rc::new(Cell::new(0u32));
    let limit = config.requests_per_child;
    let handler = config.handler_script.clone();

    let incoming = Rc::clone(&stream);
    let counter = Rc::clone(&served);
    let outgoing = Rc::clone(&stream);
    // The first call to this request source is the boot boundary: PHP has
    // built the application and is asking for work for the first time.
    let mut fork_here = crate::preboot::Once::new(config.preboot);
    let pool_size = config.children;

    // Taken here, not earlier: everything phrust opens for itself — this
    // listener, its clone — must be on the `before` side, or phrust's own
    // descriptors read as ones the worker script opened.
    if config.preboot {
        crate::preboot::snapshot_before_boot();
    }

    let result = phrust_php::run_worker(
        &script,
        move || {
            loop {
                if fork_here.take() {
                    // Returns only in a child; the zygote stays in there and
                    // forks replacements for the life of the process.
                    let crate::preboot::Role::Child = crate::preboot::fork_pool_here(pool_size);
                }
                if limit != 0 && counter.get() >= limit {
                    return None;
                }

                // Take a connection if we do not have one.
                if incoming.borrow().is_none() {
                    match listener.accept() {
                        Ok((accepted, _)) => *incoming.borrow_mut() = Some(accepted),
                        Err(error) => {
                            eprintln!("phrust child: accept failed: {error}");
                            return None;
                        }
                    }
                }

                let request = {
                    let mut held = incoming.borrow_mut();
                    let connection = held.as_mut().expect("a connection was just taken");
                    read_request(connection)
                };

                match request {
                    Some(request) => {
                        counter.set(counter.get() + 1);
                        return phrust_php::request_info(&http_request(&request), &handler).ok();
                    }
                    // This client is finished; wait for the next one. The
                    // application stays booted throughout.
                    None => *incoming.borrow_mut() = None,
                }
            }
        },
        move |parts| {
            let mut held = outgoing.borrow_mut();
            let Some(connection) = held.as_mut() else {
                return;
            };
            let frames = [
                Frame::ResponseHead {
                    status: parts.status,
                    headers: parts.headers,
                },
                Frame::ResponseChunk(parts.body),
                Frame::ResponseEnd {
                    child_exiting: false,
                },
            ];
            for frame in &frames {
                if connection.write_all(&encode(frame)).is_err() {
                    *held = None;
                    return;
                }
            }
        },
    );

    if let Err(error) = result {
        eprintln!("phrust child: worker script failed: {error}");
        return 1;
    }
    0
}

/// Serves one request at a time, with the server in charge of the loop.
fn serve_per_request(listener: &UnixListener, config: &ZygoteConfig) -> i32 {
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

/// The wire request as the PHP layer wants it.
fn http_request(request: &PhpRequest) -> phrust_php::HttpRequest {
    phrust_php::HttpRequest {
        method: request.method.clone(),
        uri: request.uri.clone(),
        query: request.query.clone(),
        headers: request.headers.clone(),
        body: request.body.clone(),
        remote_addr: request.remote_addr.clone(),
        script_name: request.script_name.clone(),
        path_info: request.path_info.clone(),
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

    // Worker mode tears down the request instead of the process, so the child
    // survives and an application assuming one request per process still works.
    // Fork-per-request keeps the warm heap instead and runs PHP's full shutdown
    // only on the child's last request, when there is nothing left to protect.
    let outcome = match config.isolation {
        // Worker mode never reaches here: the PHP script owns the loop and
        // requests arrive through `phrust_handle_request()` instead.
        Isolation::Worker => unreachable!("worker mode is driven from PHP"),
        // The request is torn down and the process survives.
        Isolation::RequestCycle => phrust_php::serve_isolated(&http, &script),
        // The process is torn down and, until then, the request is not — except
        // on the child's last request, when there is nothing left to protect.
        Isolation::ForkPerRequest => {
            let end = if exiting {
                phrust_php::RequestEnd::Final
            } else {
                phrust_php::RequestEnd::Reuse
            };
            phrust_php::serve(&http, &script, end)
        }
    };

    let served = match outcome {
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
