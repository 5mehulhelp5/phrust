//! phrust command line entrypoint.
#![warn(missing_docs)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};

mod supervisor;

use supervisor::Supervisor;

#[derive(Parser)]
#[command(name = "phrust", version, about = "A Rust HTTP server with PHP booted once")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Runs the HTTP server and its zygote.
    Serve {
        /// Address to listen on.
        #[arg(long, default_value = "0.0.0.0:8080")]
        listen: SocketAddr,
        /// Script executed once, before any fork.
        #[arg(long)]
        boot: Option<PathBuf>,
        /// Script executed for every request. Use this or --docroot.
        #[arg(long, required_unless_present = "docroot", conflicts_with = "docroot")]
        handler: Option<PathBuf>,
        /// Document root to serve, resolving scripts and static files per request.
        #[arg(long)]
        docroot: Option<PathBuf>,
        /// Front controller inside the document root.
        #[arg(long, default_value = "index.php")]
        index: String,
        /// Number of children.
        #[arg(long, default_value_t = 4)]
        children: usize,
        /// Requests a child serves before exiting. 0 means unlimited.
        #[arg(long, default_value_t = 1)]
        requests_per_child: u32,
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
        // The zygote must never enter a tokio runtime: it has to stay
        // single-threaded so that fork() is sound.
        Command::Zygote {
            socket,
            boot,
            handler,
            docroot,
            children,
            requests_per_child,
        } => {
            let config = phrust_zygote::ZygoteConfig {
                ini: String::new(),
                boot_script: boot,
                handler_script: handler,
                docroot,
                socket_path: socket,
                children,
                requests_per_child,
            };
            // `run` returns `Result<Infallible, _>`: it only ever returns on failure.
            let Err(error) = phrust_zygote::run(config);
            eprintln!("zygote failed: {error}");
            std::process::exit(1);
        }
        Command::Serve {
            listen,
            boot,
            handler,
            docroot,
            index,
            children,
            requests_per_child,
        } => serve(listen, boot, handler, docroot, index, children, requests_per_child),
    }
}

#[allow(clippy::too_many_arguments)]
fn serve(
    listen: SocketAddr,
    boot: Option<PathBuf>,
    handler: Option<PathBuf>,
    docroot: Option<PathBuf>,
    index: String,
    children: usize,
    requests_per_child: u32,
) {
    // In document-root mode the child still needs a handler for the frames the
    // master sends with no script named; the front controller is the right one.
    let handler = handler.unwrap_or_else(|| {
        docroot
            .as_ref()
            .expect("clap requires one of --handler or --docroot")
            .join(&index)
    });
    let socket = std::env::temp_dir().join(format!("phrust-{}.sock", std::process::id()));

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
    if let Some(docroot) = &docroot {
        args.push("--docroot".into());
        args.push(docroot.clone().into());
    }
    if let Some(boot) = boot {
        args.push("--boot".into());
        args.push(boot.into());
    }

    if requests_per_child != 1 {
        tracing::warn!(
            requests_per_child,
            "children will be reused, so the entry script runs more than once \
             per child. Most framework front controllers cannot survive that - \
             Symfony's public/index.php uses require_once, so its second \
             execution does nothing and returns an empty 200. Use \
             --requests-per-child 1 unless the entry script is known to be \
             re-executable. See docs/internals/warm-request-mechanism.md"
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

    // The zygote is spawned before the runtime is built. It is a separate
    // process, so the master's threads cannot reach it - but building the
    // runtime first would be a latent trap for anyone who later tries to move
    // the zygote in-process. See docs/internals/fork-model.md.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let site = phrust_master::Site {
        docroot: docroot.clone(),
        index,
        routing: phrust_master::Routing::default(),
    };
    let result = runtime.block_on(phrust_master::serve(listen, pool, site));

    supervisor.stop();

    if let Err(error) = result {
        eprintln!("server failed: {error}");
        std::process::exit(1);
    }
}
