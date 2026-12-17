use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=PHRUST_PHP_CONFIG");
    println!("cargo:rerun-if-changed=src/bridge.c");
    let config = std::env::var("PHRUST_PHP_CONFIG").unwrap_or_else(|_| "php-config".into());
    let out = Command::new(config)
        .arg("--includes")
        .output()
        .expect("php-config");
    assert!(out.status.success());
    let mut shim = cc::Build::new();
    for flag in String::from_utf8(out.stdout).unwrap().split_whitespace() {
        shim.include(flag.strip_prefix("-I").expect("PHP include path"));
    }
    shim.file("src/bridge.c")
        .flag_if_supported("-Wno-unused-parameter")
        .compile("fiber_lab");
}
