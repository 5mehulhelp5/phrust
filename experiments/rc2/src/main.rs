//! Standalone probe for the original driver comparison.
use phrust_master::{Routing, Site};
use std::path::Path;
use std::time::Duration;

fn main() -> Result<(), String> {
    if !phrust_php::is_zts() {
        return Err("The lab requires a thread-safe PHP build".into());
    }
    let slots: usize = std::env::var("RC2_SLOTS")
        .unwrap_or("1".into())
        .parse()
        .map_err(|_| "invalid slots")?;
    if !(1..=32).contains(&slots) {
        return Err("RC2_SLOTS must be 1..32".into());
    }
    let port: u16 = std::env::var("RC2_PORT")
        .unwrap_or("8181".into())
        .parse()
        .map_err(|_| "bad port")?;
    let mode = std::env::var("RC2_DRIVER").unwrap_or_else(|_| "fibers".into());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(match mode.as_str() {
        "fibers" => "worker.php",
        "amp" => "async/worker.php",
        _ => return Err("RC2_DRIVER must be fibers or amp".into()),
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let site = Site {
        docroot: None,
        index: "index.php".into(),
        routing: Routing::default(),
    };
    let options = phrust_fiber_lab::Options {
        listen: ([127, 0, 0, 1], port).into(),
        threads: 1,
        script,
        slots,
        ini: "opcache.enable=1\nopcache.jit_buffer_size=0".into(),
        timeout: Duration::from_secs(3),
        grace: Duration::from_secs(4),
    };
    phrust_fiber_lab::serve(options, runtime, site)
}
