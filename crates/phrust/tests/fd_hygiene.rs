//! A boot script must not leave sockets open.
//!
//! Children inherit every descriptor the zygote holds. A database or cache
//! connection opened during bootstrap is therefore shared by every child, and
//! they will interleave writes into one protocol stream. The corruption that
//! follows looks like a database bug, not a phrust bug, so this must fail
//! loudly at startup rather than subtly under load.

use std::io::Read;
use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

/// Starts a server with the given boot script and returns (exited_ok, stderr).
fn start_with_boot(port: u16, boot: &str) -> (bool, String) {
    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--boot",
            &workspace(boot),
            "--handler",
            &workspace("fixtures/resilience/handler.php"),
            "--children",
            "2",
            // Boot scripts belong to the fork model: worker mode runs none,
            // because PHP's request shutdown would free whatever they built.
            "--mode",
            "fork-per-request",
            "--requests-per-child",
            "0",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn phrust");

    // Either it exits (refused), or it starts serving.
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut exited = None;
    let mut serving = false;
    while Instant::now() < deadline {
        if let Some(status) = server.try_wait().expect("try_wait") {
            exited = Some(status);
            break;
        }
        let ok = std::process::Command::new("curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                "--max-time",
                "5",
                &format!("http://127.0.0.1:{port}/"),
            ])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ok {
            serving = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut stderr = String::new();
    if serving {
        server.kill().ok();
        server.wait().ok();
    } else if exited.is_none() {
        server.kill().ok();
        server.wait().ok();
        panic!("server neither started nor exited within the timeout");
    }
    if let Some(pipe) = server.stderr.as_mut() {
        let _ = pipe.read_to_string(&mut stderr);
    }

    (serving, stderr)
}

#[test]
fn a_boot_script_that_opens_a_socket_is_refused() {
    let (serving, stderr) = start_with_boot(18130, "fixtures/fdhygiene/socket-boot.php");

    assert!(
        !serving,
        "the server started with a socket left open by the boot script; every \
         child now shares it. stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("socket"),
        "the error must say what is wrong - a socket survived the boot script. \
         stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("boot"),
        "the error must point at the boot script, which is what the operator \
         has to change. stderr was:\n{stderr}"
    );
}

#[test]
fn a_boot_script_without_sockets_starts_normally() {
    // The guard must not be so eager that ordinary boot scripts trip it.
    let (serving, stderr) = start_with_boot(18131, "fixtures/fdhygiene/clean-boot.php");

    assert!(
        serving,
        "a boot script that opens no sockets was wrongly refused. stderr:\n{stderr}"
    );
}
