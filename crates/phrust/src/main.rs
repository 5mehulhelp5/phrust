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
        /// Script executed for each request.
        #[arg(long)]
        handler: PathBuf,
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
            children,
            requests_per_child,
        } => {
            let config = phrust_zygote::ZygoteConfig {
                ini: String::new(),
                boot_script: boot,
                handler_script: handler,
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
            children,
            requests_per_child,
        } => serve(listen, boot, handler, children, requests_per_child),
    }
}

fn serve(
    listen: SocketAddr,
    boot: Option<PathBuf>,
    handler: PathBuf,
    children: usize,
    requests_per_child: u32,
) {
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
    if let Some(boot) = boot {
        args.push("--boot".into());
        args.push(boot.into());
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

    let result = runtime.block_on(phrust_master::serve(listen, pool));

    supervisor.stop();

    if let Err(error) = result {
        eprintln!("server failed: {error}");
        std::process::exit(1);
    }
}
