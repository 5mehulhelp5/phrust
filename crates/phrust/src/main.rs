//! phrust command line entrypoint.
#![warn(missing_docs)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};

mod config;
mod init;
mod supervisor;

use config::Config;
use phrust_zygote::Isolation;
use supervisor::Supervisor;

#[derive(Parser)]
#[command(name = "phrust", version, about = "A Rust HTTP server with PHP booted once")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Inspects a PHP application and writes a phrust.toml that runs it.
    Init {
        /// Application root. Defaults to the current directory.
        path: Option<PathBuf>,
        /// Replace an existing phrust.toml.
        #[arg(long)]
        force: bool,
    },
    /// Runs the HTTP server and its zygote.
    ///
    /// Every option may come from a `phrust.toml` instead; flags given here
    /// override the file.
    Serve {
        /// Configuration file to read.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Address to listen on.
        #[arg(long)]
        listen: Option<SocketAddr>,
        /// Address to serve /health, /ready and /metrics on.
        #[arg(long)]
        status_listen: Option<SocketAddr>,
        /// Seconds to let in-flight requests finish after a stop signal.
        #[arg(long)]
        shutdown_grace: Option<u64>,
        /// Script executed once, before any fork.
        #[arg(long)]
        boot: Option<PathBuf>,
        /// Script executed for every request. Use this or --docroot.
        #[arg(long, conflicts_with = "docroot")]
        handler: Option<PathBuf>,
        /// Document root to serve, resolving scripts and static files per request.
        #[arg(long)]
        docroot: Option<PathBuf>,
        /// Front controller inside the document root.
        #[arg(long)]
        index: Option<String>,
        /// Script that boots the application and loops (worker mode).
        #[arg(long)]
        worker: Option<PathBuf>,
        /// Probe the document root for the requested path. Off sends every
        /// request to the front controller.
        #[arg(long)]
        discover: Option<bool>,
        /// Serve static files found in the document root.
        #[arg(long)]
        static_files: Option<bool>,
        /// Number of children.
        #[arg(long)]
        children: Option<usize>,
        /// Requests a child serves before exiting. 0 means unlimited.
        #[arg(long)]
        requests_per_child: Option<u32>,
        /// Let each child accept connections itself, with SO_REUSEPORT.
        /// Worker mode only.
        #[arg(long)]
        direct: Option<bool>,
        /// Boot the worker script in the zygote and fork children into it.
        /// Worker mode only.
        #[arg(long)]
        preboot: Option<bool>,
        /// Children in a second, request-cycle pool that runs routing fallback
        /// scripts. 0 disables it. Worker mode only.
        #[arg(long)]
        fallback_children: Option<usize>,
        /// Isolation model: "worker" (the application boots once and loops),
        /// "request-cycle" (php-fpm's model, the default), or
        /// "fork-per-request" (a child forked from a warm zygote).
        #[arg(long)]
        mode: Option<String>,
    },
    /// Runs only the zygote. Started by `serve`; not intended for direct use.
    #[command(hide = true)]
    Zygote {
        /// Worker socket path.
        #[arg(long)]
        socket: PathBuf,
        /// Script executed once, before any fork.
        #[arg(long)]
        boot: Option<PathBuf>,
        /// Script executed for each request.
        #[arg(long)]
        handler: PathBuf,
        /// Document root, when the master resolves scripts per request.
        #[arg(long)]
        docroot: Option<PathBuf>,
        /// Script that boots the application and loops, in worker mode.
        #[arg(long)]
        worker: Option<PathBuf>,
        /// Newline-separated PHP ini overrides.
        #[arg(long, default_value = "")]
        ini: String,
        /// Isolation model: "worker", "request-cycle" or "fork-per-request".
        #[arg(long, default_value = "request-cycle")]
        isolation: String,
        /// Address each child binds itself, with SO_REUSEPORT.
        #[arg(long)]
        direct_listen: Option<SocketAddr>,
        /// Boot the worker script here and fork children into it.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = false)]
        preboot: bool,
        /// Front controller inside the document root.
        #[arg(long, default_value = "index.php")]
        index: String,
        /// Probe the document root for the requested path.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        discover: bool,
        /// Serve static files found in the document root.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        static_files: bool,
        /// A directory whose missing files a script generates, as
        /// `prefix=/static/,script=static.php,query=resource,strip_version=true`.
        #[arg(long)]
        fallback: Vec<String>,
        /// A directory under the document root where .php must not execute.
        #[arg(long)]
        no_execute: Vec<String>,
        /// Number of children.
        #[arg(long)]
        children: usize,
        /// Requests a child serves before exiting.
        #[arg(long)]
        requests_per_child: u32,
    },
}

fn main() {
    tracing_subscriber::fmt()
        // Logs go to stderr so stdout stays clean for anything piped out of
        // the server, which is what every other server does.
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cli = Cli::parse();

    match cli.command {
        Command::Init { path, force } => match init::run(path, force) {
            Ok(()) => {}
            Err(error) => {
                eprintln!("phrust init: {error}");
                std::process::exit(1);
            }
        },
        // The zygote must never enter a tokio runtime: it has to stay
        // single-threaded so that fork() is sound.
        Command::Zygote {
            socket,
            boot,
            handler,
            docroot,
            worker,
            ini,
            isolation,
            direct_listen,
            preboot,
            index,
            discover,
            static_files,
            fallback,
            no_execute,
            children,
            requests_per_child,
        } => {
            let isolation = match isolation.parse::<Isolation>() {
                Ok(isolation) => isolation,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            };
            let config = phrust_zygote::ZygoteConfig {
                ini,
                isolation,
                worker_script: worker,
                boot_script: boot,
                handler_script: handler,
                docroot,
                socket_path: socket,
                direct_listen,
                preboot,
                index,
                routing: phrust_master::Routing {
                    discover,
                    static_files,
                    fallbacks: fallback
                        .iter()
                        .map(|text| match config::Fallback::from_arg(text) {
                            Ok(parsed) => parsed.to_routing(),
                            Err(error) => {
                                eprintln!("{error}");
                                std::process::exit(2);
                            }
                        })
                        .collect(),
                    no_execute,
                },
                children,
                requests_per_child,
            };
            // `run` returns `Result<Infallible, _>`: it only ever returns on failure.
            let Err(error) = phrust_zygote::run(config);
            eprintln!("zygote failed: {error}");
            std::process::exit(1);
        }
        Command::Serve {
            config,
            listen,
            status_listen,
            shutdown_grace,
            boot,
            handler,
            docroot,
            index,
            worker,
            discover,
            static_files,
            children,
            requests_per_child,
            mode,
            direct,
            preboot,
            fallback_children,
        } => {
            let mut settings = match &config {
                Some(path) => match Config::load(path) {
                    Ok(settings) => settings,
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(2);
                    }
                },
                None => Config::default(),
            };

            // Flags override the file.
            if let Some(listen) = listen {
                settings.server.listen = listen;
            }
            if let Some(status) = status_listen {
                settings.server.status_listen = Some(status);
            }
            if let Some(grace) = shutdown_grace {
                settings.server.shutdown_grace = grace;
            }
            if boot.is_some() {
                settings.php.boot = boot;
            }
            if handler.is_some() {
                settings.php.handler = handler;
                settings.php.docroot = None;
            }
            if docroot.is_some() {
                settings.php.docroot = docroot;
                settings.php.handler = None;
            }
            if let Some(index) = index {
                settings.php.index = index;
            }
            if worker.is_some() {
                settings.php.worker = worker;
            }
            if let Some(discover) = discover {
                settings.routing.discover = discover;
            }
            if let Some(static_files) = static_files {
                settings.routing.static_files = static_files;
            }
            if let Some(children) = children {
                settings.pool.children = children;
            }
            if requests_per_child.is_some() {
                settings.pool.requests_per_child = requests_per_child;
            }
            if let Some(direct) = direct {
                settings.pool.direct = direct;
            }
            if let Some(preboot) = preboot {
                settings.pool.preboot = preboot;
            }
            if let Some(n) = fallback_children {
                settings.pool.fallback_children = n;
            }
            if let Some(mode) = mode {
                settings.pool.mode = match mode.parse::<Isolation>() {
                    Ok(isolation) => isolation,
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(2);
                    }
                };
            }

            if settings.php.docroot.is_none() && settings.php.handler.is_none() {
                eprintln!("set --docroot or --handler, or php.docroot in a config file");
                std::process::exit(2);
            }

            serve(settings)
        }
    }
}

fn serve(settings: Config) {
    let listen = settings.server.listen;
    let boot = settings.php.boot.clone();
    let docroot = settings.php.docroot.clone();
    let index = settings.php.index.clone();
    let children = settings.pool.children;
    let requests_per_child = settings.pool.requests_per_child();
    let isolation = settings.pool.mode;
    // Only worker mode can hand the socket to the children: any other model
    // needs the master to decide which script runs, and PHP is not looping.
    let direct = settings.pool.direct && isolation == Isolation::Worker;
    if settings.pool.direct && !direct {
        tracing::warn!(
            mode = isolation.name(),
            "pool.direct only applies to worker mode; the master will serve"
        );
    }
    // Same shape as direct: only worker mode has a script to pre-boot. Under
    // fork-per-request the zygote already boots, via the boot script.
    let preboot = settings.pool.preboot && isolation == Isolation::Worker;
    if settings.pool.preboot && !preboot {
        tracing::warn!(
            mode = isolation.name(),
            "pool.preboot only applies to worker mode; ignoring"
        );
    }
    // Direct mode takes the master out of the request path, which disarms every
    // setting the master would have acted on per request. Say so, one warning
    // each, rather than let a documented feature silently do nothing.
    for disarmed in settings.direct_disarms() {
        tracing::warn!("{disarmed}");
    }

    // In document-root mode the child still needs a handler for the frames the
    // master sends with no script named; the front controller is the right one.
    let handler = settings.php.handler.clone().unwrap_or_else(|| {
        docroot
            .as_ref()
            .expect("one of docroot or handler is set by this point")
            .join(&index)
    });
    let socket = std::env::temp_dir().join(format!("phrust-{}.sock", std::process::id()));
    let handler_for_fallback = handler.clone();
    let index_name = index.clone();

    let mut args: Vec<std::ffi::OsString> = vec![
        "zygote".into(),
        "--socket".into(),
        socket.clone().into(),
        "--handler".into(),
        handler.into(),
        "--children".into(),
        children.to_string().into(),
        "--requests-per-child".into(),
        requests_per_child.to_string().into(),
    ];
    for line in config::suspect_ini_lines(&settings.php.ini) {
        tracing::warn!(
            line = %line,
            "php.ini line is not a directive PHP will accept. Its comment \
             character is ';', not '#'; a line PHP cannot parse invalidates the \
             rest of the block, so directives after it are silently ignored"
        );
    }
    if !settings.php.ini.is_empty() {
        args.push("--ini".into());
        args.push(settings.php.ini.clone().into());
    }
    if let Some(docroot) = &docroot {
        args.push("--docroot".into());
        args.push(docroot.clone().into());
    }
    if let Some(boot) = boot {
        args.push("--boot".into());
        args.push(boot.into());
    }

    args.push("--isolation".into());
    args.push(isolation.name().into());
    args.push("--index".into());
    args.push(index.clone().into());
    args.push("--discover".into());
    args.push(settings.routing.discover.to_string().into());
    args.push("--static-files".into());
    args.push(settings.routing.static_files.to_string().into());
    for entry in &settings.routing.fallbacks {
        args.push("--fallback".into());
        args.push(entry.to_arg().into());
    }
    // A child resolving its own requests, in direct mode, applies exactly the
    // same rule as the master. The boundary must not depend on who answered.
    for prefix in &settings.routing.no_execute {
        args.push("--no-execute".into());
        args.push(prefix.clone().into());
    }
    if direct {
        args.push("--direct-listen".into());
        args.push(listen.to_string().into());
    }
    if preboot {
        args.push("--preboot".into());
        args.push("true".into());
    }
    if let Some(worker) = &settings.php.worker {
        args.push("--worker".into());
        args.push(worker.clone().into());
    }

    if isolation == Isolation::ForkPerRequest && requests_per_child != 1 {
        tracing::warn!(
            requests_per_child,
            "children will be reused, so the entry script runs more than once \
             per child. Most framework front controllers cannot survive that - \
             Symfony's public/index.php uses require_once, so its second \
             execution does nothing and returns an empty 200. Use \
             --requests-per-child 1 unless the entry script is known to be \
             re-executable, or worker mode (pool.mode = \"worker\") to boot the \
             application once and keep it. Reused children also leak about 3.5 kB per request \
             that carries query, POST or cookie data - a known unfixed bug. See \
             docs/internals/memory.md"
        );
    }

    // A second pool, request-cycle, for routing fallback scripts. Generating an
    // asset is developer-mode work that must not run inside a resident worker,
    // and isolation is a property of a pool — so it needs its own pool rather
    // than its own server. Two zygotes under one master keeps this one binary,
    // which is the whole argument for phrust on Magento.
    let fallback = (settings.pool.fallback_children > 0
        && isolation == Isolation::Worker
        // In direct mode the master never dispatches, so the pool would hold
        // children and receive no request, ever. The disarm warning above
        // already said so.
        && !direct)
        .then(|| {
            let socket =
                std::env::temp_dir().join(format!("phrust-fallback-{}.sock", std::process::id()));
            let children = settings.pool.fallback_children;
            let mut args: Vec<std::ffi::OsString> = vec![
                "zygote".into(),
                "--socket".into(),
                socket.clone().into(),
                "--handler".into(),
                handler_for_fallback.clone().into(),
                "--children".into(),
                children.to_string().into(),
                "--requests-per-child".into(),
                // A generated asset is exactly the case a fresh process is for.
                "1".into(),
                "--isolation".into(),
                Isolation::RequestCycle.name().into(),
                "--index".into(),
                index.clone().into(),
                "--discover".into(),
                settings.routing.discover.to_string().into(),
                "--static-files".into(),
                settings.routing.static_files.to_string().into(),
            ];
            if !settings.php.ini.is_empty() {
                args.push("--ini".into());
                args.push(settings.php.ini.clone().into());
            }
            if let Some(docroot) = &docroot {
                args.push("--docroot".into());
                args.push(docroot.clone().into());
            }
            for entry in &settings.routing.fallbacks {
                args.push("--fallback".into());
                args.push(entry.to_arg().into());
            }
            for prefix in &settings.routing.no_execute {
                args.push("--no-execute".into());
                args.push(prefix.clone().into());
            }
            (socket, children, args)
        });

    if settings.pool.fallback_children > 0 && isolation != Isolation::Worker {
        tracing::warn!(
            mode = isolation.name(),
            "pool.fallback_children only applies to worker mode; the whole pool \
             already tears down between requests"
        );
    }

    let supervisor = Arc::new(Supervisor::new(
        std::env::current_exe().expect("current executable"),
        args,
        socket.clone(),
    ));

    if let Err(error) = supervisor.start() {
        eprintln!("{error}");
        std::process::exit(1);
    }

    // Restart the zygote if it dies. A plain thread, not a tokio task: the
    // supervisor blocks, and the master never forks so threads are safe here.
    let watcher = Arc::clone(&supervisor);
    std::thread::spawn(move || watcher.supervise());

    let pool = Arc::new(phrust_master::Pool::new(socket.clone(), children));

    // One worker pool per route prefix. Same machinery as the fallback pool,
    // pointed at a worker rather than at request-cycle children, and carrying an
    // environment — because an application that binds an area for the life of a
    // process has to be told which area before it boots.
    // Route pools exist for the master to dispatch to, so they only start when
    // the master is in the request path: worker mode, and not direct. The
    // warnings above and below say so; before this gate the pools were spawned
    // anyway and sat holding children that could never receive a request.
    let routes_apply = isolation == Isolation::Worker && !direct;
    let route_pools: Vec<(String, Arc<Supervisor>, Arc<phrust_master::Pool>)> = settings
        .pool
        .route
        .iter()
        .filter(|_| routes_apply)
        .enumerate()
        .map(|(index, route)| {
            let socket = std::env::temp_dir()
                .join(format!("phrust-route{index}-{}.sock", std::process::id()));
            let worker: std::ffi::OsString = route.worker.clone().into();
            let mut args: Vec<std::ffi::OsString> = vec![
                "zygote".into(),
                "--socket".into(),
                socket.clone().into(),
                "--handler".into(),
                worker.clone(),
                "--worker".into(),
                worker,
                "--children".into(),
                route.children.to_string().into(),
                "--requests-per-child".into(),
                requests_per_child.to_string().into(),
                "--isolation".into(),
                Isolation::Worker.name().into(),
                "--index".into(),
                index_name.clone().into(),
                "--discover".into(),
                settings.routing.discover.to_string().into(),
                "--static-files".into(),
                settings.routing.static_files.to_string().into(),
            ];
            for prefix in &settings.routing.no_execute {
                args.push("--no-execute".into());
                args.push(prefix.clone().into());
            }
            if !settings.php.ini.is_empty() {
                args.push("--ini".into());
                args.push(settings.php.ini.clone().into());
            }
            if let Some(docroot) = &docroot {
                args.push("--docroot".into());
                args.push(docroot.clone().into());
            }
            if preboot {
                args.push("--preboot".into());
                args.push("true".into());
            }
            let env: Vec<(String, String)> = route
                .env
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect();

            let supervisor = Arc::new(Supervisor::with_env(
                std::env::current_exe().expect("current executable"),
                args,
                socket.clone(),
                env,
            ));
            if let Err(error) = supervisor.start() {
                eprintln!("route pool {}: {error}", route.prefix);
                std::process::exit(1);
            }
            let watcher = Arc::clone(&supervisor);
            std::thread::spawn(move || watcher.supervise());
            tracing::info!(
                prefix = %route.prefix,
                children = route.children,
                "route pool ready"
            );
            (
                route.prefix.clone(),
                supervisor,
                Arc::new(phrust_master::Pool::new(socket, route.children)),
            )
        })
        .collect();

    if !settings.pool.route.is_empty() && isolation != Isolation::Worker {
        tracing::warn!(
            mode = isolation.name(),
            "pool.route only applies to worker mode; ignoring"
        );
    }

    let fallback_pool = fallback.map(|(socket, children, args)| {
        let supervisor = Arc::new(Supervisor::new(
            std::env::current_exe().expect("current executable"),
            args,
            socket.clone(),
        ));
        if let Err(error) = supervisor.start() {
            eprintln!("fallback pool: {error}");
            std::process::exit(1);
        }
        let watcher = Arc::clone(&supervisor);
        std::thread::spawn(move || watcher.supervise());
        tracing::info!(children, "fallback pool ready (request-cycle)");
        (supervisor, Arc::new(phrust_master::Pool::new(socket, children)))
    });

    // The zygote is spawned before the runtime is built. It is a separate
    // process, so the master's threads cannot reach it - but building the
    // runtime first would be a latent trap for anyone who later tries to move
    // the zygote in-process. See docs/internals/fork-model.md.
    if direct {
        // Nothing to relay here: the children hold the listening socket. The
        // master stays to keep them alive, to answer on the status listener,
        // and to end the tree deliberately on a stop signal. What it cannot do
        // from outside the request path is drain — the in-flight requests live
        // in the children, where the master cannot see them — which is what
        // the shutdown_grace warning above is about.
        tracing::info!(%listen, children, "phrust listening (children serve directly)");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        if let Some(status_listen) = settings.server.status_listen {
            // The per-request gauges and counters read zero here — the master
            // no longer sees requests — but children, restarts, /health and
            // /ready are as real as ever, and restarts is the one that alerts.
            let status = phrust_master::Status {
                pool: Arc::clone(&pool),
                named: Vec::new(),
                zygote_restarts: vec![("default".to_owned(), supervisor.restarts())],
            };
            runtime.spawn(async move {
                if let Err(error) = phrust_master::serve_status(status_listen, status).await {
                    tracing::error!(%error, "status listener stopped");
                }
            });
        }
        runtime.block_on(async {
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("signal handler");
            let mut interrupt =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                    .expect("signal handler");
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        });
        supervisor.stop();
        return;
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let site = phrust_master::Site {
        docroot: docroot.clone(),
        index,
        routing: phrust_master::Routing {
            discover: settings.routing.discover,
            static_files: settings.routing.static_files,
            fallbacks: settings
                .routing
                .fallbacks
                .iter()
                .map(config::Fallback::to_routing)
                .collect(),
            no_execute: settings.routing.no_execute.clone(),
        },
    };
    // Health and metrics, if configured, on their own listener.
    if let Some(status_listen) = settings.server.status_listen {
        let status = phrust_master::Status {
            pool: Arc::clone(&pool),
            named: fallback_pool
                .as_ref()
                .map(|(_, p)| ("fallback".to_owned(), Arc::clone(p)))
                .into_iter()
                .chain(
                    route_pools
                        .iter()
                        .map(|(prefix, _, p)| (prefix.clone(), Arc::clone(p))),
                )
                .collect(),
            // Every supervisor, not just the default pool's: a route or
            // fallback zygote crash-looping must reach the restart alert too.
            zygote_restarts: std::iter::once(("default".to_owned(), supervisor.restarts()))
                .chain(
                    fallback_pool
                        .as_ref()
                        .map(|(supervisor, _)| ("fallback".to_owned(), supervisor.restarts())),
                )
                .chain(
                    route_pools
                        .iter()
                        .map(|(prefix, supervisor, _)| (prefix.clone(), supervisor.restarts())),
                )
                .collect(),
        };
        runtime.spawn(async move {
            if let Err(error) = phrust_master::serve_status(status_listen, status).await {
                tracing::error!(%error, "status listener stopped");
            }
        });
    }

    let result = runtime.block_on(phrust_master::serve(
        listen,
        pool,
        fallback_pool.as_ref().map(|(_, pool)| Arc::clone(pool)),
        route_pools
            .iter()
            .map(|(prefix, _, pool)| (prefix.clone(), Arc::clone(pool)))
            .collect(),
        site,
        std::time::Duration::from_secs(settings.server.shutdown_grace),
    ));

    for (_, supervisor, _) in &route_pools {
        supervisor.stop();
    }
    if let Some((supervisor, _)) = &fallback_pool {
        supervisor.stop();
    }
    supervisor.stop();

    if let Err(error) = result {
        eprintln!("server failed: {error}");
        std::process::exit(1);
    }
}
