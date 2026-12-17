//! phrust command line entrypoint.
#![warn(missing_docs)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};

mod config;
mod in_process;
mod init;
mod supervisor;

use config::{Config, RequestFormat};
use phrust_zygote::Isolation;
use supervisor::Supervisor;

#[derive(Parser)]
#[command(
    name = "phrust",
    version,
    about = "A Rust HTTP server with PHP booted once"
)]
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
        /// Main php.ini file. Overrides php.ini_file in the config.
        #[arg(long)]
        php_ini: Option<PathBuf>,
        /// Address to listen on.
        #[arg(long)]
        listen: Option<SocketAddr>,
        /// Address to serve /health, /ready and /metrics on.
        #[arg(long)]
        status_listen: Option<SocketAddr>,
        /// Seconds to let in-flight requests finish after a stop signal.
        #[arg(long)]
        shutdown_grace: Option<u64>,
        /// Wall-clock deadline for a PHP request in seconds.
        #[arg(long)]
        request_timeout: Option<u32>,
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
        /// Worker callback input. Overrides pool.request_format.
        #[arg(long, value_enum)]
        request_format: Option<RequestFormat>,
        /// Let each child accept connections itself, with SO_REUSEPORT.
        /// Worker mode only.
        #[arg(long)]
        direct: Option<bool>,
        /// Run worker threads inside this HTTP process. Requires ZTS PHP.
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        in_process: Option<bool>,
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
        #[arg(long)]
        ready_socket: Option<PathBuf>,
        #[arg(long, default_value_t = 60)]
        request_timeout: u32,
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
        /// Main PHP configuration file for this pool.
        #[arg(long)]
        php_ini: Option<PathBuf>,
        /// Newline-separated PHP ini overrides.
        #[arg(long, default_value = "")]
        ini: String,
        /// Serialized store configuration. Open LMDB only after fork.
        #[arg(long)]
        store: Option<String>,
        /// Isolation model: "worker", "request-cycle" or "fork-per-request".
        #[arg(long, default_value = "request-cycle")]
        isolation: String,
        #[arg(long)]
        native_requests: bool,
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
        #[arg(long)]
        recycle_memory_mib: Option<usize>,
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
            ready_socket,
            request_timeout,
            boot,
            handler,
            docroot,
            worker,
            php_ini,
            ini,
            store,
            isolation,
            native_requests,
            direct_listen,
            preboot,
            index,
            discover,
            static_files,
            fallback,
            no_execute,
            children,
            requests_per_child,
            recycle_memory_mib,
        } => {
            phrust_php::set_native_requests(native_requests);
            phrust_php::set_worker_recycle_limit(recycle_memory_mib);
            let isolation = match isolation.parse::<Isolation>() {
                Ok(isolation) => isolation,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            };
            if let Some(raw) = store {
                let setup = toml::from_str(&raw)
                    .map_err(|e| e.to_string())
                    .and_then(|store| {
                        phrust_store::install(store, false).map_err(|e| e.to_string())
                    });
                if let Err(error) = setup {
                    eprintln!("zygote store: {error}");
                    std::process::exit(2);
                }
            }
            let config = phrust_zygote::ZygoteConfig {
                ini,
                isolation,
                worker_script: worker,
                boot_script: boot,
                handler_script: handler,
                docroot,
                socket_path: socket,
                ready_socket,
                request_timeout,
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
            let Err(error) = phrust_zygote::run_with_ini_file(config, php_ini.as_deref());
            eprintln!("zygote failed: {error}");
            std::process::exit(1);
        }
        Command::Serve {
            config,
            php_ini,
            listen,
            status_listen,
            shutdown_grace,
            request_timeout,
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
            request_format,
            direct,
            in_process,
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
            if let Some(file) = php_ini {
                settings.php.ini_file = Some(file);
            }
            if let Some(listen) = listen {
                settings.server.listen = listen;
            }
            if let Some(status) = status_listen {
                settings.server.status_listen = Some(status);
            }
            if let Some(grace) = shutdown_grace {
                settings.server.shutdown_grace = grace;
            }
            if let Some(timeout) = request_timeout {
                settings.server.request_timeout = timeout;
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
            if let Some(format) = request_format {
                settings.pool.request_format = format;
            }
            if let Some(in_process) = in_process {
                settings.pool.in_process = in_process;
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

            if let Err(error) = settings.validate() {
                eprintln!("{error}");
                std::process::exit(2);
            }
            serve(settings)
        }
    }
}

fn configure_php(args: &mut Vec<std::ffi::OsString>, settings: &Config) {
    if let Some(limit) = settings.pool.recycle_memory_mib {
        args.push("--recycle-memory-mib".into());
        args.push(limit.to_string().into());
    }
    if let Some(path) = &settings.php.ini_file {
        args.push("--php-ini".into());
        args.push(path.into());
    }
    if !settings.php.ini.is_empty() {
        args.push("--ini".into());
        args.push(settings.php.ini.clone().into());
    }
    if let Some(store) = &settings.store {
        args.push("--store".into());
        args.push(toml::to_string(store).expect("validated store").into());
    }
}

fn serve(settings: Config) {
    phrust_php::set_native_requests(settings.pool.request_format == RequestFormat::Native);
    phrust_php::set_worker_recycle_limit(settings.pool.recycle_memory_mib);
    if let Some(store) = &settings.store {
        let setup = if settings.pool.in_process {
            phrust_store::install(store.clone(), true)
        } else {
            // Validate permissions and create the environments before listening.
            // Each worker will reopen them independently after fork.
            phrust_store::Store::open(store)
                .map(drop)
                .and_then(|()| phrust_store::install(store.clone(), false))
        };
        if let Err(error) = setup {
            eprintln!("cannot open store: {error}");
            std::process::exit(2);
        }
    }
    let listen = settings.server.listen;
    let boot = settings.php.boot.clone();
    // Fallback scripts are joined directly onto the document root. Give the
    // master and every worker the same absolute base for script metadata and
    // .user.ini, even when the configuration uses a relative root.
    let docroot = settings.php.docroot.as_ref().map(|root| {
        root.canonicalize().unwrap_or_else(|error| {
            eprintln!("cannot resolve document root '{}': {error}", root.display());
            std::process::exit(2);
        })
    });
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
    for line in config::suspect_ini_lines(&settings.php.ini) {
        tracing::warn!(
            line = %line,
            "php.ini line is not a directive PHP will accept. Its comment \
             character is ';', not '#'; a line PHP cannot parse invalidates the \
             rest of the block, so directives after it are silently ignored"
        );
    }
    let site = phrust_master::Site {
        docroot: docroot.clone(),
        index: index.clone(),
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
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    // A small relay keeps HTTP and IPC tasks on the same core more often.
    // Scale with PHP concurrency and the CPUs available to run it. Respect
    // an explicit thread count, e.g. for sites serving many static files.
    if isolation == Isolation::Worker
        && !direct
        && std::env::var_os("TOKIO_WORKER_THREADS").is_none()
    {
        let capacity = settings.pool.route.iter().fold(
            children.saturating_add(settings.pool.fallback_children),
            |total, route| total.saturating_add(route.children),
        );
        let available = std::thread::available_parallelism().map_or(1, usize::from);
        runtime.worker_threads(capacity.min(available).div_ceil(8).max(1));
    }
    let runtime = runtime.enable_all().build().expect("tokio runtime");
    let status_listener = settings.server.status_listen.map(|address| {
        runtime
            .block_on(tokio::net::TcpListener::bind(address))
            .unwrap_or_else(|error| {
                eprintln!("cannot bind status listener {address}: {error}");
                std::process::exit(1);
            })
    });
    if settings.pool.in_process {
        #[cfg(feature = "amphp")]
        if settings.pool.amphp {
            let script = settings.php.worker.expect("validated AMPHP worker");
            let options = phrust_fiber_lab::Options {
                listen,
                threads: children,
                slots: settings.pool.amphp_concurrency.unwrap_or(1),
                script,
                ini: settings.php.ini,
                timeout: std::time::Duration::from_secs(settings.server.request_timeout.into()),
                grace: std::time::Duration::from_secs(settings.server.shutdown_grace),
            };
            tracing::warn!(
                workers = options.threads,
                slots = options.slots,
                "experimental AMPHP driver, PHP globals are shared within a worker and sessions disabled"
            );
            if let Err(error) = phrust_fiber_lab::serve(options, runtime, site) {
                eprintln!("AMPHP worker failed: {error}");
                std::process::exit(1);
            }
            return;
        }
        if let Err(error) = in_process::serve(&settings, runtime, site, handler, status_listener) {
            eprintln!("in-process server failed: {error}");
            std::process::exit(1);
        }
        return;
    }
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
    configure_php(&mut args, &settings);
    if settings.pool.request_format == RequestFormat::Native {
        args.push("--native-requests".into());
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
             application once and keep it."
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
            configure_php(&mut args, &settings);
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

    let _guard = runtime.enter();
    let start_pool = |socket: PathBuf, children: usize, mut args: Vec<std::ffi::OsString>, env| {
        let timeout = settings.server.request_timeout;
        let pool = phrust_master::Pool::supervised(socket.clone(), children, timeout)
            .unwrap_or_else(|error| {
                eprintln!("cannot bind readiness socket: {error}");
                std::process::exit(1)
            });
        args.extend([
            "--ready-socket".into(),
            socket.with_extension("live").into(),
            "--request-timeout".into(),
            timeout.to_string().into(),
        ]);
        let supervisor = Arc::new(Supervisor::with_env(
            std::env::current_exe().expect("current executable"),
            args,
            socket,
            env,
        ));
        if let Err(error) = supervisor.start() {
            supervisor.stop();
            eprintln!("{error}");
            std::process::exit(1);
        }
        let watcher = supervisor.clone();
        let monitored = pool.clone();
        std::thread::spawn(move || watcher.supervise(&monitored));
        (supervisor, pool)
    };
    let (supervisor, pool) = start_pool(socket, children, args, Vec::new());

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
            configure_php(&mut args, &settings);
            if route.request_format.unwrap_or(settings.pool.request_format) == RequestFormat::Native
            {
                args.push("--native-requests".into());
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

            let (supervisor, pool) = start_pool(socket, route.children, args, env);
            (route.prefix.clone(), supervisor, pool)
        })
        .collect();

    if !settings.pool.route.is_empty() && isolation != Isolation::Worker {
        tracing::warn!(
            mode = isolation.name(),
            "pool.route only applies to worker mode; ignoring"
        );
    }

    let fallback_pool =
        fallback.map(|(socket, children, args)| start_pool(socket, children, args, Vec::new()));

    if direct {
        // Nothing to relay here: the children hold the listening socket. The
        // master stays to keep them alive, to answer on the status listener,
        // and to end the tree deliberately on a stop signal. What it cannot do
        // from outside the request path is drain — the in-flight requests live
        // in the children, where the master cannot see them — which is what
        // the shutdown_grace warning above is about.
        tracing::info!(%listen, children, "phrust listening (children serve directly)");
        if let Some(listener) = status_listener {
            // The per-request gauges and counters read zero here — the master
            // no longer sees requests — but children, restarts, /health and
            // /ready are as real as ever, and restarts is the one that alerts.
            let status = phrust_master::Status {
                pool: Arc::clone(&pool),
                named: Vec::new(),
                zygote_restarts: vec![("default".to_owned(), supervisor.restarts())],
            };
            runtime.spawn(async move {
                if let Err(error) = phrust_master::serve_status_listener(listener, status).await {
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
        pool.begin_drain();
        supervisor.stop();
        return;
    }

    // Health and metrics, if configured, on their own listener.
    if let Some(listener) = status_listener {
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
            if let Err(error) = phrust_master::serve_status_listener(listener, status).await {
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
