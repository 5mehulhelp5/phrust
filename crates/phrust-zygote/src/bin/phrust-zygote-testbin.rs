//! Minimal single-threaded zygote host, used by the integration tests.
//!
//! The test harness is multithreaded, and `fork()` from a threaded process is
//! precisely what this design forbids, so the zygote must be spawned as its own
//! process rather than called in-process.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert_eq!(
        args.len(),
        6,
        "usage: phrust-zygote-testbin <socket> <boot.php> <handler.php> <children> <requests_per_child>"
    );

    let config = phrust_zygote::ZygoteConfig {
        ini: String::new(),
        ready_socket: None,
        request_timeout: 60,
        boot_script: Some(args[2].clone().into()),
        handler_script: args[3].clone().into(),
        direct_listen: None,
        preboot: false,
        index: "index.php".to_owned(),
        routing: Default::default(),
        socket_path: args[1].clone().into(),
        docroot: None,
        worker_script: None,
        // The tests that use this binary exercise the warm-heap model.
        isolation: phrust_zygote::Isolation::ForkPerRequest,
        children: args[4].parse().expect("children"),
        requests_per_child: args[5].parse().expect("requests_per_child"),
    };

    // `run` returns `Result<Infallible, _>`: it only ever returns on failure.
    let Err(error) = phrust_zygote::run(config);
    eprintln!("zygote failed: {error}");
    std::process::exit(1);
}
