//! Locates PHP through `php-config` and compiles the C shim against it.

use std::process::Command;

fn php_config(arg: &str) -> String {
    let output =
        Command::new(std::env::var_os("PHRUST_PHP_CONFIG").unwrap_or_else(|| "php-config".into()))
            .arg(arg)
            .output()
            .expect(
                "php-config not found - is php-devel installed? (build inside the dev container)",
            );
    assert!(output.status.success(), "php-config {arg} failed");
    String::from_utf8(output.stdout)
        .expect("php-config returned non-utf8")
        .trim()
        .to_string()
}

fn main() {
    println!("cargo:rerun-if-env-changed=PHRUST_PHP_CONFIG");
    if std::env::var_os("PHRUST_PHP_CONFIG").is_some() {
        let prefix = php_config("--prefix");
        println!("cargo:rustc-link-search=native={prefix}/lib");
    }
    let include_dir = php_config("--include-dir");

    let mut build = cc::Build::new();
    build.file("src/shim.c");
    build.define(
        "PHRUST_VERSION",
        concat!("\"", env!("CARGO_PKG_VERSION"), "\""),
    );
    // PHP's headers include each other by these roots.
    build.include(&include_dir);
    for sub in ["main", "Zend", "TSRM", "ext"] {
        build.include(format!("{include_dir}/{sub}"));
    }
    build.flag_if_supported("-Wno-unused-parameter");
    build.compile("phrust_shim");

    println!("cargo:rustc-link-lib=dylib=php");
    println!("cargo:rerun-if-changed=src/shim.c");
    println!("cargo:rerun-if-changed=src/shim.h");
    println!("cargo:rerun-if-changed=src/store.h");
    println!("cargo:rerun-if-changed=src/native.h");
    println!("cargo:rerun-if-changed=src/ini_check.h");
    println!("cargo:rerun-if-changed=src/watch.h");
}
