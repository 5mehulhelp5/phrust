//! Locates PHP through `php-config` and compiles the C shim against it.

use std::process::Command;

fn php_config(arg: &str) -> String {
    let output = Command::new("php-config")
        .arg(arg)
        .output()
        .expect("php-config not found - is php-devel installed? (build inside the dev container)");
    assert!(output.status.success(), "php-config {arg} failed");
    String::from_utf8(output.stdout)
        .expect("php-config returned non-utf8")
        .trim()
        .to_string()
}

fn main() {
    let include_dir = php_config("--include-dir");

    let mut build = cc::Build::new();
    build.file("src/shim.c");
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
}
