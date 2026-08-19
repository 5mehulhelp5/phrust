//! phrust command line entrypoint.
#![warn(missing_docs)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};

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

    let exe = std::env::current_exe().expect("current executable");
    let mut command = std::process::Command::new(exe);
    command
        .arg("zygote")
        .arg("--socket")
        .arg(&socket)
        .arg("--handler")
        .arg(&handler)
        .arg("--children")
        .arg(children.to_string())
        .arg("--requests-per-child")
        .arg(requests_per_child.to_string());
    if let Some(boot) = &boot {
        command.arg("--boot").arg(boot);
    }
    let mut zygote = command.spawn().expect("spawn zygote");

    // The boot script may legitimately take seconds; that is the point.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !socket.exists() {
        if std::time::Instant::now() > deadline {
            let _ = zygote.kill();
            let _ = zygote.wait();
            eprintln!("zygote did not bind {} in time", socket.display());
            std::process::exit(1);
        }
        if let Ok(Some(status)) = zygote.try_wait() {
            eprintln!("zygote exited before becoming ready: {status}");
            std::process::exit(1);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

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

    let _ = zygote.kill();
    // Reap it: a killed child that is never waited on becomes a zombie.
    let _ = zygote.wait();
    let _ = std::fs::remove_file(&socket);

    if let Err(error) = result {
        eprintln!("server failed: {error}");
        std::process::exit(1);
    }
}
